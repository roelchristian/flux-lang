//! T.09 evidence for the existing context cursor, using actual injected
//! host operations. This module does not establish VM ownership.
use flux_lang::{
    diagnostic::Category,
    hir::ExecutionIr,
    hir_eval::{run_admitted_in_host, with_registrum},
    modules::{self, LoadedProgram},
    parser,
    semantic::{prepare, Mode, Prepared},
    CancellationToken, Error, HostCapabilities, HostCapability, HostEnvironment, OpenedInput,
    RuntimeInput, RuntimeOptions,
};
use std::{
    cell::RefCell,
    io::{self, Cursor, Read, Write},
    path::Path,
    rc::Rc,
};

#[derive(Clone, Debug, Eq, PartialEq)]
enum Event {
    Open(String),
    Read(String),
    Drop(String),
    Write(Vec<u8>),
    Flush,
}

type Trace = Rc<RefCell<Vec<Event>>>;

#[derive(Clone, Copy)]
enum CleanupCut {
    No,
    CancelAfterBytes,
    CancelAndFail,
}

#[derive(Clone, Copy)]
struct Plan<'a> {
    missing: &'a [&'a str],
    cleanup_cut: CleanupCut,
}

impl<'a> Plan<'a> {
    fn ordinary(missing: &'a [&'a str]) -> Self {
        Self {
            missing,
            cleanup_cut: CleanupCut::No,
        }
    }
}

struct Files<'a> {
    trace: Trace,
    token: &'a CancellationToken,
    plan: Plan<'a>,
}

impl RuntimeInput for Files<'_> {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.trace.borrow_mut().push(Event::Open(path.to_owned()));
        if self.plan.missing.contains(&path) {
            return Err(io::ErrorKind::NotFound.into());
        }
        let cut = if path == "cleanup" {
            self.plan.cleanup_cut
        } else {
            CleanupCut::No
        };
        Ok(OpenedInput {
            reader: Box::new(Reader {
                path: path.into(),
                data: Cursor::new(path.as_bytes().to_vec()),
                trace: self.trace.clone(),
                first: true,
                cut,
                token: self.token.clone(),
            }),
            byte_len: Some(path.len() as u64),
        })
    }
}

struct Reader {
    path: String,
    data: Cursor<Vec<u8>>,
    trace: Trace,
    first: bool,
    cut: CleanupCut,
    token: CancellationToken,
}

impl Read for Reader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.first {
            self.first = false;
            self.trace.borrow_mut().push(Event::Read(self.path.clone()));
            match self.cut {
                CleanupCut::No => {}
                CleanupCut::CancelAfterBytes => {
                    let count = self.data.read(bytes)?;
                    assert!(count > 0);
                    self.token.cancel();
                    return Ok(count);
                }
                CleanupCut::CancelAndFail => {
                    self.token.cancel();
                    return Err(io::ErrorKind::NotFound.into());
                }
            }
        }
        self.data.read(bytes)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.trace.borrow_mut().push(Event::Drop(self.path.clone()));
    }
}

struct Console(Trace);
impl Write for Console {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().push(Event::Write(bytes.to_vec()));
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.borrow_mut().push(Event::Flush);
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Observation {
    result: Result<u8, Error>,
    trace: Vec<Event>,
}

#[derive(Clone, Copy)]
enum Entry {
    Prepared,
    Admitted,
}

fn observe(
    prepared: &Prepared<'_>,
    grants: HostCapabilities,
    plan: Plan<'_>,
    options: RuntimeOptions,
    vm: bool,
    entry: Entry,
) -> Observation {
    let token = CancellationToken::new();
    let trace = Trace::default();
    let controlled = !matches!(plan.cleanup_cut, CleanupCut::No);
    let host = HostEnvironment {
        files: &mut Files {
            trace: trace.clone(),
            token: &token,
            plan,
        },
        stdin: &mut io::empty(),
        arguments: &[],
        stdout: &mut Console(trace.clone()),
        capabilities: grants,
    };
    let result = with_registrum(vm, || match entry {
        Entry::Prepared if controlled => prepared.run_in_host_cancellation(host, options, &token),
        Entry::Prepared => prepared.run_in_host(host, options),
        Entry::Admitted => run_admitted_in_host(
            ExecutionIr::admit(prepared.execution_ir().program()).unwrap(),
            host,
            options,
            controlled.then_some(&token),
        ),
    });
    assert!(!controlled || token.is_cancelled());
    Observation {
        result: result.map(|run| run.status),
        trace: trace.take(),
    }
}

fn paired(
    prepared: &Prepared<'_>,
    grants: HostCapabilities,
    plan: Plan<'_>,
    check: impl Fn(Observation),
) {
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        let expected = observe(prepared, grants, plan, options, false, Entry::Prepared);
        for entry in [Entry::Prepared, Entry::Admitted] {
            for vm in [false, true] {
                assert_eq!(
                    observe(prepared, grants, plan, options, vm, entry),
                    expected
                );
            }
        }
        check(expected);
    }
}

fn loaded(name: &str) -> LoadedProgram {
    let root = Path::new(option_env!("CARGO_MANIFEST_DIR").unwrap_or("."));
    modules::load(root.join("benchmarks/actio_iii").join(name)).unwrap()
}

fn file_trace(path: &str, present: bool) -> Vec<Event> {
    let mut trace = vec![Event::Open(path.into())];
    if present {
        trace.extend([Event::Read(path.into()), Event::Drop(path.into())]);
    }
    trace
}

fn print_trace(text: &str) -> [Event; 3] {
    [
        Event::Write(text.as_bytes().to_vec()),
        Event::Write(b"\n".to_vec()),
        Event::Flush,
    ]
}

fn grants() -> HostCapabilities {
    HostCapabilities::NONE
        .with(HostCapability::FileRead)
        .with(HostCapability::ConsoleOutput)
}

#[test]
fn actio_control_rechecks_grants_and_short_circuits_the_nominal_result_context() {
    let source = include_str!("../../benchmarks/actio_iii/guarded_context.flx");
    let (definitions, _) = source.split_once("\n!^ =>\n").unwrap();
    let passive = parser::parse(&format!("{definitions}\n! =>\n    ()\n")).unwrap();
    let passive = prepare(&passive, Mode::Script).unwrap();
    paired(&passive, grants(), Plan::ordinary(&[]), |seen| {
        assert_eq!(seen.result, Ok(0));
        assert!(seen.trace.is_empty());
    });

    let program = loaded("guarded_context.flx");
    let prepared = program.prepare(Mode::Script).unwrap();
    let no_reads = grants().without(HostCapability::FileRead);
    let no_console = grants().without(HostCapability::ConsoleOutput);
    let expected_reads = || {
        let mut trace = file_trace("first", true);
        trace.extend(file_trace("second", true));
        trace
    };
    let success = |seen: Observation| {
        let mut expected = expected_reads();
        expected.extend(print_trace("ok second"));
        assert_eq!(seen.result, Ok(0));
        assert_eq!(seen.trace, expected);
    };
    paired(&prepared, grants(), Plan::ordinary(&[]), success);
    paired(&prepared, no_reads, Plan::ordinary(&[]), |seen| {
        assert_eq!(seen.result, Ok(0));
        assert_eq!(seen.trace, print_trace("err denied first"));
    });
    paired(&prepared, grants(), Plan::ordinary(&["first"]), |seen| {
        let mut expected = file_trace("first", false);
        expected.extend(print_trace("err missing first"));
        assert_eq!(seen.result, Ok(0));
        assert_eq!(seen.trace, expected);
    });
    paired(&prepared, no_console, Plan::ordinary(&[]), |seen| {
        assert_eq!(seen.trace, expected_reads());
        let error = seen.result.unwrap_err();
        assert_eq!(
            error.structured().unwrap().category,
            Category::RuntimeOperational
        );
        assert!(error.message.contains("denied stdout"), "{error:?}");
    });
    paired(&prepared, grants(), Plan::ordinary(&[]), success);
}

#[test]
fn actio_control_context_preserves_typed_cleanup_precedence_and_close_order() {
    let program = loaded("guarded_settle.flx");
    let prepared = program.prepare(Mode::Script).unwrap();
    for (missing, output) in [
        (&[][..], "ok primary"),
        (&["primary"][..], "err primary_failed missing primary"),
        (&["cleanup"][..], "err cleanup_failed missing cleanup"),
        (
            &["primary", "cleanup"][..],
            "err both_failed missing primary err missing cleanup",
        ),
    ] {
        paired(&prepared, grants(), Plan::ordinary(missing), |seen| {
            let mut expected = print_trace("start").to_vec();
            expected.extend(file_trace("primary", !missing.contains(&"primary")));
            expected.extend(file_trace("cleanup", !missing.contains(&"cleanup")));
            expected.extend(print_trace(output));
            expected.extend(print_trace("done"));
            assert_eq!(seen.result, Ok(0));
            assert_eq!(seen.trace, expected);
        });
    }
}

#[test]
fn actio_control_cancelled_cleanup_drops_reader_and_never_settles_prior_failure() {
    let program = loaded("guarded_settle.flx");
    let prepared = program.prepare(Mode::Script).unwrap();
    for cleanup_cut in [CleanupCut::CancelAfterBytes, CleanupCut::CancelAndFail] {
        let plan = Plan {
            missing: &["primary"],
            cleanup_cut,
        };
        paired(&prepared, grants(), plan, |seen| {
            let mut expected = print_trace("start").to_vec();
            expected.extend(file_trace("primary", false));
            expected.extend(file_trace("cleanup", true));
            assert_eq!(seen.trace, expected);
            let error = seen.result.unwrap_err();
            let diagnostic = error.structured().unwrap();
            assert_eq!(diagnostic.category, Category::RuntimeDomain);
            assert!(diagnostic.related.is_empty());
            assert_eq!(error.message, "R0001: execution cancelled");
            let rendered = program.diagnostic(&error);
            assert!(rendered.contains("guarded_settle.flx:6:15:"), "{rendered}");
        });
    }
    paired(&prepared, grants(), Plan::ordinary(&["primary"]), |seen| {
        let mut expected = print_trace("start").to_vec();
        expected.extend(file_trace("primary", false));
        expected.extend(file_trace("cleanup", true));
        expected.extend(print_trace("err primary_failed missing primary"));
        expected.extend(print_trace("done"));
        assert_eq!(seen.result, Ok(0));
        assert_eq!(seen.trace, expected);
    });
}

fn assert_owned(source: &Prepared<'_>, status: u8, expected_hosts: usize) {
    let trace = Trace::default();
    let (run, metrics, _) = with_registrum(true, || {
        source.run_with_host_execution_metrics(
            &mut Files {
                trace: trace.clone(),
                token: &CancellationToken::new(),
                plan: Plan::ordinary(&[]),
            },
            &mut io::empty(),
            &[],
            &mut Console(trace.clone()),
            RuntimeOptions::default(),
            true,
        )
    })
    .unwrap();
    assert_eq!(run.status, status);
    assert_eq!(metrics.hir_dispatches + metrics.hir_root_action_entries, 0);
    assert_eq!(metrics.vm_image_entries, 1);
    assert_eq!(metrics.vm_context_action_forced, 1);
    assert_eq!(metrics.vm_context_callback_entered, 1);
    assert_eq!(metrics.vm_context_callback_returned, 1);
    assert_eq!(metrics.vm_context_action_returned, 1);
    assert_eq!(metrics.vm_host_leaf_entered, expected_hosts);
    assert_eq!(metrics.vm_host_leaf_returned, expected_hosts);
}

#[test]
fn actio_control_owned_cleanup_closes_each_reader_and_does_not_resume_after_cancel() {
    let program = loaded("owned-cleanup.flx");
    let prepared = program.prepare(Mode::Script).unwrap();
    assert_owned(&prepared, 19, 3);
    for (missing, text) in [(&[][..], "primary"), (&["primary"][..], "primary failure")] {
        paired(&prepared, grants(), Plan::ordinary(missing), |seen| {
            let mut trace = file_trace("primary", missing.is_empty());
            trace.extend(file_trace("cleanup", true));
            trace.extend(print_trace(text));
            assert_eq!(seen.result, Ok(19));
            assert_eq!(seen.trace, trace);
        });
    }
    paired(
        &prepared,
        grants().without(HostCapability::ConsoleOutput),
        Plan::ordinary(&[]),
        |seen| {
            let mut trace = file_trace("primary", true);
            trace.extend(file_trace("cleanup", true));
            assert_eq!(seen.result, Ok(23));
            assert_eq!(seen.trace, trace);
        },
    );
    for cleanup_cut in [CleanupCut::CancelAfterBytes, CleanupCut::CancelAndFail] {
        paired(
            &prepared,
            grants(),
            Plan {
                missing: &["primary"],
                cleanup_cut,
            },
            |seen| {
                let mut trace = file_trace("primary", false);
                trace.extend(file_trace("cleanup", true));
                assert_eq!(seen.trace, trace);
                let error = seen.result.unwrap_err();
                assert!(error.message.contains("cancelled"), "{error:?}");
                assert_eq!(
                    error.start,
                    include_str!("../../benchmarks/actio_iii/owned-cleanup.flx")
                        .find("! io.read")
                        .unwrap(),
                );
            },
        );
    }
}

#[test]
fn actio_control_owned_result_bind_absorbs_failure_at_the_first_leaf() {
    let program = loaded("owned-result.flx");
    let prepared = program.prepare(Mode::Script).unwrap();
    assert_owned(&prepared, 0, 3);
    for (missing, text) in [(&[][..], "second"), (&["first"][..], "first failed")] {
        paired(&prepared, grants(), Plan::ordinary(missing), |seen| {
            let mut trace = file_trace("first", missing.is_empty());
            if missing.is_empty() {
                trace.extend(file_trace("second", true));
            }
            trace.extend(print_trace(text));
            assert_eq!(seen.result, Ok(0));
            assert_eq!(seen.trace, trace);
        });
    }
    paired(
        &prepared,
        grants().without(HostCapability::FileRead),
        Plan::ordinary(&[]),
        |seen| {
            assert_eq!(seen.result, Ok(0));
            assert_eq!(seen.trace, print_trace("first failed"));
        },
    );
}

#[test]
fn actio_control_owned_optional_bind_does_not_invoke_after_absence() {
    let source = r#"
<< act
next(value:n):!(?n) := act.pure (?1 (+ value 1n))
! =>
    missing:?n := ?0
    stalled := ! (act.bind_optional &next (act.pure missing))
    live := ! (act.bind_optional &next (act.pure (?1 20n)))
    ? (?+ stalled) 0n (?! live)
"#;
    let parsed = parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    paired(&prepared, grants(), Plan::ordinary(&[]), |observation| {
        assert_eq!(observation.result, Ok(21));
        assert!(observation.trace.is_empty());
    });
    let (result, metrics, _) = with_registrum(true, || {
        prepared.run_with_host_execution_metrics(
            &mut flux_lang::FsInput,
            &mut io::empty(),
            &[],
            &mut Vec::new(),
            RuntimeOptions::default(),
            true,
        )
    })
    .unwrap();
    assert_eq!(result.status, 21);
    assert_eq!(metrics.hir_dispatches + metrics.hir_root_action_entries, 0);
    assert_eq!(metrics.vm_context_action_forced, 2);
    assert_eq!(metrics.vm_context_action_returned, 2);
    assert_eq!(metrics.vm_context_callback_entered, 1);
    assert_eq!(metrics.vm_context_callback_returned, 1);
}
