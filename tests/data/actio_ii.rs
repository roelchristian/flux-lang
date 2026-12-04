//! Reference witnesses for Actio II. Passing with Registrum enabled does not
//! establish VM ownership yet: the T.07 implementation must add that gate.
use flux_lang::{
    hir::{ExecutionIr, ExprKind},
    hir_eval, parser,
    semantic::{prepare, Mode, Prepared},
    CancellationToken, Error, HostCapabilities, HostCapability, HostEnvironment, OpenedInput,
    ResourcePolicy, RuntimeInput, RuntimeOptions,
};
use std::io::{self, Cursor, Write};

const INERT: &str = include_str!("../../benchmarks/qualification/transitus/actio-ii/inert.flx");
const REPLAY: &str = include_str!("../../benchmarks/qualification/transitus/actio-ii/replay.flx");
const MIXED: &str = include_str!("../../benchmarks/qualification/transitus/actio-ii/mixed.flx");
const NESTED: &str =
    include_str!("../../benchmarks/qualification/transitus/actio-ii/nested-payload.flx");
const GRANTS: &str =
    include_str!("../../benchmarks/qualification/transitus/actio-ii/live-grants.flx");
const DEPTH_WORK: &str =
    include_str!("../../benchmarks/qualification/transitus/actio-ii/depth-work.flx");
const FATAL: &str = include_str!("../../benchmarks/qualification/transitus/actio-ii/fatal-use.flx");
const NONLEXICAL: &str =
    include_str!("../../benchmarks/qualification/transitus/actio-ii/outside-effect.flx");

#[derive(Default)]
struct Input {
    opened: Vec<String>,
}

impl RuntimeInput for Input {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.opened.push(path.to_owned());
        Ok(OpenedInput {
            reader: Box::new(Cursor::new(b"checked")),
            byte_len: Some(7),
        })
    }
}

#[derive(Default)]
struct Sink {
    bytes: Vec<u8>,
    cancel_after_first_write: Option<CancellationToken>,
}

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        if let Some(token) = self.cancel_after_first_write.take() {
            token.cancel();
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

type Observation = (Result<u8, Error>, Vec<u8>, Vec<String>);

fn run(
    prepared: &Prepared<'_>,
    vm: bool,
    granted: HostCapabilities,
    options: RuntimeOptions,
    cancel_after_write: bool,
) -> Observation {
    let mut files = Input::default();
    let token = CancellationToken::new();
    let mut output = Sink {
        cancel_after_first_write: cancel_after_write.then(|| token.clone()),
        ..Sink::default()
    };
    let mut stdin = io::empty();
    let host = HostEnvironment {
        files: &mut files,
        stdin: &mut stdin,
        arguments: &[],
        stdout: &mut output,
        capabilities: granted,
    };
    let value = hir_eval::with_registrum(vm, || {
        if cancel_after_write {
            prepared.run_in_host_cancellation(host, options, &token)
        } else {
            prepared.run_in_host(host, options)
        }
    });
    assert_eq!(token.is_cancelled(), cancel_after_write);
    (value.map(|out| out.status), output.bytes, files.opened)
}

fn console() -> HostCapabilities {
    HostCapabilities::NONE.with(HostCapability::ConsoleOutput)
}

#[test]
fn construction_is_inert_replay_is_fresh_and_action_payloads_remain_suspended() {
    for (source, status, expected, grants) in [
        (INERT, 0, &b""[..], HostCapabilities::NONE),
        (REPLAY, 0, &b"20\n40\n20\n"[..], console()),
        (MIXED, 17, &b""[..], HostCapabilities::NONE),
        (NESTED, 21, &b"outer\nbetween\ninner\n"[..], console()),
    ] {
        let parsed = parser::parse(source).unwrap();
        let checked = prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            for vm in [false, true] {
                assert_eq!(
                    run(
                        &checked,
                        vm,
                        grants,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                        false,
                    ),
                    (Ok(status), expected.to_vec(), Vec::new()),
                    "{source}",
                );
            }
        }
    }
}

#[test]
fn the_same_checked_action_source_uses_the_grants_of_each_execution() {
    let parsed = parser::parse(GRANTS).unwrap();
    let checked = prepare(&parsed, Mode::Script).unwrap();
    let file = HostCapabilities::NONE.with(HostCapability::FileRead);
    let all = file.with(HostCapability::ConsoleOutput);
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        for vm in [false, true] {
            for grants in [HostCapabilities::NONE, all, file, HostCapabilities::NONE] {
                let (outcome, printed, opened) = run(&checked, vm, grants, options, false);
                if grants == all {
                    assert_eq!(outcome, Ok(0));
                    assert_eq!(printed, b"checked\n");
                    assert_eq!(opened, ["injected.txt"]);
                } else {
                    let error = outcome.unwrap_err();
                    assert!(printed.is_empty());
                    if grants == file {
                        assert!(error.message.contains("denied stdout"), "{error:?}");
                        assert_eq!(opened, ["injected.txt"]);
                    } else {
                        assert!(error.message.contains("denied injected.txt"), "{error:?}");
                        assert!(opened.is_empty(), "a denied force must not read the host");
                    }
                }
            }
        }
    }
}

#[test]
fn fatal_and_cancellation_discard_all_later_resumes() {
    let fatal = parser::parse(FATAL).unwrap();
    let fatal = prepare(&fatal, Mode::Script).unwrap();
    let cancelled = parser::parse(NESTED).unwrap();
    let cancelled = prepare(&cancelled, Mode::Script).unwrap();
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        let stopped = run(&fatal, false, console(), options, false);
        assert_eq!(stopped, run(&fatal, true, console(), options, false));
        assert_eq!(stopped.1, b"entered\n");
        let error = stopped.0.unwrap_err();
        assert!(error.message.contains("division by zero"));
        assert_eq!(error.start, FATAL.find("// x 0n").unwrap());

        let stopped = run(&cancelled, false, console(), options, true);
        assert_eq!(stopped, run(&cancelled, true, console(), options, true));
        assert!(stopped
            .0
            .unwrap_err()
            .message
            .contains("execution cancelled"));
        assert!(stopped.1.starts_with(b"outer"));
        assert!(!stopped.1.windows(5).any(|line| line == b"inner"));
        assert!(!stopped.1.windows(7).any(|line| line == b"between"));
    }
}

#[test]
fn nested_forces_preserve_first_logical_depth_and_work_faults() {
    let parsed = parser::parse(DEPTH_WORK).unwrap();
    let checked = prepare(&parsed, Mode::Script).unwrap();
    let attempt = |vm, optimize, max_depth, max_work| {
        run(
            &checked,
            vm,
            HostCapabilities::NONE,
            RuntimeOptions {
                optimize,
                resources: ResourcePolicy {
                    max_depth,
                    max_work,
                    ..ResourcePolicy::default()
                },
            },
            false,
        )
    };
    for optimize in [false, true] {
        for (depth, work) in (1..=48)
            .map(|depth| (depth, 2000))
            .chain((1..=200).map(|work| (128, work)))
        {
            assert_eq!(
                attempt(true, optimize, depth, work),
                attempt(false, optimize, depth, work),
                "depth={depth}, work={work}",
            );
        }
        assert!(attempt(false, optimize, 1, 2000).0.is_err());
        assert!(attempt(false, optimize, 128, 1).0.is_err());
        assert_eq!(attempt(false, optimize, 128, 2000).0, Ok(7));
    }
}

#[test]
fn ordinary_bodies_cannot_smuggle_a_direct_or_first_class_force() {
    let invalid = parser::parse(NONLEXICAL).unwrap_err();
    assert!(invalid
        .message
        .contains("only legal inside an action block"));
    assert_eq!(invalid.start, NONLEXICAL.find("! action").unwrap());
    let reified = "use(action:!n):n := @ &! action\n";
    let invalid = parser::parse(reified).unwrap_err();
    assert!(invalid.message.contains("not a referenceable callable"));
}

#[test]
fn independent_hir_admission_rejects_a_suspended_body_reading_a_foreign_capture() {
    let source = "one(x:n):!n := ! =>\n    x\ntwo(y:n):!n := ! =>\n    y\n! =>\n    ! (two 9n)\n";
    let parsed = parser::parse(source).unwrap();
    let checked = prepare(&parsed, Mode::Script).unwrap();
    let mut forged = checked.hir().clone();
    let captures = forged
        .arena
        .iter()
        .filter_map(|node| {
            if let ExprKind::Block {
                suspended: true,
                tail: Some(tail),
                ..
            } = node.kind
            {
                if let ExprKind::Load(symbol) = forged.arena[tail.0].kind {
                    return Some((tail, symbol));
                }
            }
            None
        })
        .collect::<Vec<_>>();
    let [(_, foreign), (owned, local)] = captures[..] else {
        panic!("fixture must have two distinct captured loads");
    };
    assert_ne!(foreign, local);
    forged.arena[owned.0].kind = ExprKind::Load(foreign);
    let error = ExecutionIr::admit(&forged)
        .expect_err("independent HIR admission rejects cross-scope capture");
    assert!(
        error.message.contains("outside its lexical owner"),
        "{error:?}"
    );
    assert_eq!(error.start, forged.arena[owned.0].span.start);
}
