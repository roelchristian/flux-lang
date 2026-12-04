//! Paired host observations. Only the closed Actio III fixtures establish
//! strict VM ownership; the generic Actio IV targets remain reference oracles.
use flux_lang::{
    diagnostic::Category,
    hir::ExecutionIr,
    hir_eval::run_admitted_in_host,
    modules::{self, LoadedProgram},
    parser,
    semantic::{prepare, Mode, Prepared},
    CancellationToken, Error, ExecutionBackend as Backend, HostCapabilities, HostCapability,
    HostEnvironment, OpenedInput, RuntimeInput, RuntimeOptions,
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
    Release(String),
    Write(Vec<u8>),
    Flush,
}

type Trace = Rc<RefCell<Vec<Event>>>;

#[derive(Clone, Copy)]
enum ReadCut {
    CancelAfterBytes,
    CancelAndFail,
}

#[derive(Clone, Copy)]
struct Plan<'a> {
    missing: &'a [&'a str],
    cut: Option<(&'a str, ReadCut)>,
}

impl<'a> Plan<'a> {
    fn ordinary(missing: &'a [&'a str]) -> Self {
        Self { missing, cut: None }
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
        let cut = self
            .plan
            .cut
            .filter(|(target, _)| *target == path)
            .map(|(_, cut)| cut);
        let release_trace = self.trace.clone();
        let subject = path.to_owned();
        Ok(OpenedInput::scoped(
            Reader {
                path: path.into(),
                data: Cursor::new(path.as_bytes().to_vec()),
                trace: self.trace.clone(),
                first: true,
                cut,
                token: self.token.clone(),
            },
            Some(path.len() as u64),
            move || release_trace.borrow_mut().push(Event::Release(subject)),
        ))
    }
}

struct Reader {
    path: String,
    data: Cursor<Vec<u8>>,
    trace: Trace,
    first: bool,
    cut: Option<ReadCut>,
    token: CancellationToken,
}

impl Read for Reader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.first {
            self.first = false;
            self.trace.borrow_mut().push(Event::Read(self.path.clone()));
            match self.cut {
                None => {}
                Some(ReadCut::CancelAfterBytes) => {
                    let count = self.data.read(bytes)?;
                    assert!(count > 0);
                    self.token.cancel();
                    return Ok(count);
                }
                Some(ReadCut::CancelAndFail) => {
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
    backend: Backend,
    entry: Entry,
) -> Observation {
    let token = CancellationToken::new();
    let trace = Trace::default();
    let controlled = plan.cut.is_some();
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
    let result = backend.during(|| match entry {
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

fn compare(
    prepared: &Prepared<'_>,
    grants: HostCapabilities,
    plan: Plan<'_>,
    candidates: &[Backend],
    check: impl Fn(Observation),
) {
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        let expected = observe(
            prepared,
            grants,
            plan,
            options,
            Backend::Hir,
            Entry::Prepared,
        );
        for entry in [Entry::Prepared, Entry::Admitted] {
            assert_eq!(
                observe(prepared, grants, plan, options, Backend::Hir, entry),
                expected
            );
            for &backend in candidates {
                assert_eq!(
                    observe(prepared, grants, plan, options, backend, entry),
                    expected,
                    "{backend:?}, optimize={optimize}"
                );
            }
        }
        check(expected);
    }
}

fn paired(
    prepared: &Prepared<'_>,
    grants: HostCapabilities,
    plan: Plan<'_>,
    check: impl Fn(Observation),
) {
    // Legacy mixed execution remains a regression oracle, never a strict witness.
    compare(prepared, grants, plan, &[Backend::Preview], check);
}

fn paired_strict(
    prepared: &Prepared<'_>,
    grants: HostCapabilities,
    plan: Plan<'_>,
    check: impl Fn(Observation),
) {
    compare(
        prepared,
        grants,
        plan,
        &[Backend::Preview, Backend::Vm],
        check,
    );
}

fn loaded(name: &str) -> LoadedProgram {
    let root = Path::new(option_env!("CARGO_MANIFEST_DIR").unwrap_or("."));
    modules::load(root.join("tests/fixtures/effects/control").join(name)).unwrap()
}

fn file_trace(path: &str, present: bool) -> Vec<Event> {
    let mut trace = vec![Event::Open(path.into())];
    if present {
        trace.extend([
            Event::Read(path.into()),
            Event::Drop(path.into()),
            Event::Release(path.into()),
        ]);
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
    let source = include_str!("../../tests/fixtures/effects/control/guarded_context.flx");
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
    for cut in [ReadCut::CancelAfterBytes, ReadCut::CancelAndFail] {
        let plan = Plan {
            missing: &["primary"],
            cut: Some(("cleanup", cut)),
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
    for optimize in [false, true] {
        let trace = Trace::default();
        let (run, metrics, _) = Backend::Vm
            .during(|| {
                source.run_with_host_execution_metrics(
                    &mut Files {
                        trace: trace.clone(),
                        token: &CancellationToken::new(),
                        plan: Plan::ordinary(&[]),
                    },
                    &mut io::empty(),
                    &[],
                    &mut Console(trace.clone()),
                    RuntimeOptions {
                        optimize,
                        ..RuntimeOptions::default()
                    },
                    true,
                )
            })
            .unwrap();
        assert_eq!(run.status, status);
        assert_eq!(metrics.hir_dispatches, 0);
        assert_eq!(metrics.hir_root_action_entries, 0);
        assert_eq!(metrics.vm_image_entries, 1);
        assert_eq!(metrics.vm_context_action_forced, 1);
        assert_eq!(metrics.vm_context_callback_entered, 1);
        assert_eq!(metrics.vm_context_callback_returned, 1);
        assert_eq!(metrics.vm_context_action_returned, 1);
        assert_eq!(metrics.vm_host_leaf_entered, expected_hosts);
        assert_eq!(metrics.vm_host_leaf_returned, expected_hosts);
    }
}

#[test]
fn actio_control_owned_cleanup_closes_each_reader_and_does_not_resume_after_cancel() {
    let program = loaded("owned-cleanup.flx");
    let prepared = program.prepare(Mode::Script).unwrap();
    assert_owned(&prepared, 19, 3);
    for (missing, text) in [(&[][..], "primary"), (&["primary"][..], "primary failure")] {
        paired_strict(&prepared, grants(), Plan::ordinary(missing), |seen| {
            let mut trace = file_trace("primary", missing.is_empty());
            trace.extend(file_trace("cleanup", true));
            trace.extend(print_trace(text));
            assert_eq!(seen.result, Ok(19));
            assert_eq!(seen.trace, trace);
        });
    }
    paired_strict(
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
    for cut in [ReadCut::CancelAfterBytes, ReadCut::CancelAndFail] {
        paired_strict(
            &prepared,
            grants(),
            Plan {
                missing: &["primary"],
                cut: Some(("cleanup", cut)),
            },
            |seen| {
                let mut trace = file_trace("primary", false);
                trace.extend(file_trace("cleanup", true));
                assert_eq!(seen.trace, trace);
                let error = seen.result.unwrap_err();
                assert!(error.message.contains("cancelled"), "{error:?}");
                assert_eq!(
                    error.start,
                    include_str!("../../tests/fixtures/effects/control/owned-cleanup.flx")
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
        paired_strict(&prepared, grants(), Plan::ordinary(missing), |seen| {
            let mut trace = file_trace("first", missing.is_empty());
            if missing.is_empty() {
                trace.extend(file_trace("second", true));
            }
            trace.extend(print_trace(text));
            assert_eq!(seen.result, Ok(0));
            assert_eq!(seen.trace, trace);
        });
    }
    paired_strict(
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
    paired_strict(&prepared, grants(), Plan::ordinary(&[]), |observation| {
        assert_eq!(observation.result, Ok(21));
        assert!(observation.trace.is_empty());
    });
    let (result, metrics, _) = Backend::Vm
        .during(|| {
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

#[test]
fn actio_control_repeated_force_is_fresh_and_uses_each_execution_grant() {
    let program = loaded("repeated-force.flx");
    let prepared = program.prepare(Mode::Script).unwrap();
    let mut expected = file_trace("primary", true);
    expected.extend(print_trace("primary"));
    expected.extend(file_trace("primary", true));
    expected.extend(print_trace("primary"));

    // Use the same prepared program after a denial. Construction neither
    // opens the unused source nor carries authority from the prior run.
    let success = |seen: Observation| {
        assert_eq!(seen.result, Ok(0));
        assert_eq!(seen.trace, expected);
    };
    paired_strict(&prepared, grants(), Plan::ordinary(&[]), success);
    paired_strict(
        &prepared,
        grants().without(HostCapability::FileRead),
        Plan::ordinary(&[]),
        |seen| {
            assert!(seen.trace.is_empty(), "{seen:?}");
            assert!(seen.result.unwrap_err().message.contains("denied primary"));
        },
    );
    paired_strict(&prepared, grants(), Plan::ordinary(&[]), success);

    // These developer measurements are separate executions, not extra
    // forcing within an observed invocation. For these unrestricted metric
    // APIs, exact host grants are covered by the paired observations above.
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        let measure = |backend: Backend| {
            let trace = Trace::default();
            let (run, metrics) = backend
                .during(|| {
                    prepared.run_with_host_resource_metrics(
                        &mut Files {
                            trace: trace.clone(),
                            token: &CancellationToken::new(),
                            plan: Plan::ordinary(&[]),
                        },
                        &mut io::empty(),
                        &[],
                        &mut Console(trace.clone()),
                        options,
                    )
                })
                .unwrap();
            assert_eq!(run.status, 0);
            assert_eq!(*trace.borrow(), expected);
            (
                metrics.work_units,
                metrics.input_bytes,
                metrics.output_bytes,
            )
        };
        let hir = measure(Backend::Hir);
        assert_eq!(hir, measure(Backend::Vm));
        assert_eq!((hir.1, hir.2), (14, 16));

        let trace = Trace::default();
        let (run, metrics, _) = Backend::Vm
            .during(|| {
                prepared.run_with_host_execution_metrics(
                    &mut Files {
                        trace: trace.clone(),
                        token: &CancellationToken::new(),
                        plan: Plan::ordinary(&[]),
                    },
                    &mut io::empty(),
                    &[],
                    &mut Console(trace.clone()),
                    options,
                    false,
                )
            })
            .unwrap();
        assert_eq!(run.status, 0);
        assert_eq!(*trace.borrow(), expected);
        assert_eq!(metrics.hir_dispatches, 0);
        assert_eq!(metrics.hir_root_action_entries, 0);
        assert_eq!(metrics.vm_root_action_constructed, 1);
        assert_eq!(metrics.vm_root_action_forced, 1);
        assert_eq!(metrics.vm_host_leaf_entered, 4);
        assert_eq!(metrics.vm_host_leaf_returned, 4);
    }
}

#[test]
fn actio_control_fatal_primary_releases_the_reader_without_flux_cleanup() {
    let program = loaded("owned-cleanup.flx");
    let prepared = program.prepare(Mode::Script).unwrap();
    for cut in [ReadCut::CancelAfterBytes, ReadCut::CancelAndFail] {
        paired_strict(
            &prepared,
            grants(),
            Plan {
                missing: &[],
                cut: Some(("primary", cut)),
            },
            |seen| {
                let error = seen.result.unwrap_err();
                assert_eq!(error.message, "R0001: execution cancelled");
                // Native destruction is completed even though the pending
                // continuation never invokes the authored cleanup action.
                assert_eq!(seen.trace, file_trace("primary", true));
            },
        );
    }
}

#[test]
fn actio_control_local_factory_preserves_captures_and_forces_with_live_grants() {
    let program = loaded("local-factory-force.flx");
    let prepared = program.prepare(Mode::Script).unwrap();
    let constructed = print_trace("constructed");
    let mut first = constructed.to_vec();
    first.extend(file_trace("primary", true));
    first.extend(print_trace("primary"));
    let mut success = first.clone();
    success.extend(file_trace("cleanup", true));
    success.extend(print_trace("cleanup"));
    success.extend(file_trace("primary", true));
    success.extend(print_trace("primary"));
    paired_strict(&prepared, grants(), Plan::ordinary(&[]), |seen| {
        assert_eq!(seen.result, Ok(0));
        assert_eq!(seen.trace, success);
    });
    paired_strict(
        &prepared,
        grants().without(HostCapability::FileRead),
        Plan::ordinary(&[]),
        |seen| {
            assert!(seen.result.unwrap_err().message.contains("denied primary"));
            assert_eq!(seen.trace, constructed);
        },
    );
    paired_strict(&prepared, grants(), Plan::ordinary(&["cleanup"]), |seen| {
        assert!(seen.result.unwrap_err().message.contains("missing cleanup"));
        let mut expected = first.clone();
        expected.extend(file_trace("cleanup", false));
        assert_eq!(seen.trace, expected);
    });
    for cut in [ReadCut::CancelAfterBytes, ReadCut::CancelAndFail] {
        paired_strict(
            &prepared,
            grants(),
            Plan {
                missing: &[],
                cut: Some(("cleanup", cut)),
            },
            |seen| {
                assert_eq!(
                    seen.result.unwrap_err().message,
                    "R0001: execution cancelled"
                );
                let mut expected = first.clone();
                expected.extend(file_trace("cleanup", true));
                assert_eq!(seen.trace, expected);
            },
        );
    }

    for optimize in [false, true] {
        let measure = |backend: Backend| {
            let trace = Trace::default();
            let (run, metrics, work) = backend
                .during(|| {
                    prepared.run_with_host_execution_metrics(
                        &mut Files {
                            trace: trace.clone(),
                            token: &CancellationToken::new(),
                            plan: Plan::ordinary(&[]),
                        },
                        &mut io::empty(),
                        &[],
                        &mut Console(trace.clone()),
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                        true,
                    )
                })
                .unwrap();
            assert_eq!(run.status, 0);
            assert_eq!(trace.take(), success);
            (metrics, work.unwrap().work_units)
        };
        let (_, reference_work) = measure(Backend::Hir);
        let (preview, preview_work) = measure(Backend::Preview);
        let (vm, vm_work) = measure(Backend::Vm);
        assert_eq!((preview_work, vm_work), (reference_work, reference_work));
        // The inert contextual site means the old Preview selector would
        // otherwise select a whole image. New factory proofs are explicit opt-in.
        assert!(preview.hir_dispatches > 0);
        assert_eq!(preview.hir_root_action_entries, 1);
        assert_eq!(vm.hir_dispatches, 0);
        assert_eq!(vm.hir_root_action_entries, 0);
        assert_eq!(vm.vm_nested_action_constructed, 3);
        assert_eq!(vm.vm_nested_action_entered, 3);
        assert_eq!(vm.vm_nested_action_returned, 3);
        assert_eq!(vm.vm_host_leaf_entered, 7);
        assert_eq!(vm.vm_host_leaf_returned, 7);
    }
}
