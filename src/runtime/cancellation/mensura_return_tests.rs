//! Freeze the reference semantics for guarded VM return preparation. Opt-in
//! parity alone cannot witness that the VM owns this route; T.05 must also
//! add positive VM return witnesses and rejection at the HIR boundary.
use super::{during_poll_countdown, CancellationToken};
use crate::{
    hir_eval::with_registrum,
    parser::{parse, Program},
    semantic::{prepare, Mode, Prepared},
    Error, FsInput, RuntimeOptions,
};

// The computed dimension, rather than a plain reference to ~n, survives
// into the admitted runtime contract as an actual pending result guard.
const NESTED: &str = r#"leaf(a: array[z | ~n]): array[z | (+ ~n 0)] := + a 1z
middle(a: array[z | ~n]): array[z | (+ ~n 0)] := leaf a
outer(a: array[z | ~n]): array[z | (+ ~n 0)] := middle a
answer := outer (form [2n] [11z 12z])
!^ =>
    ! print (,. answer)
"#;

const DEPTH: &str = r#"descend(n:n, a: array[z | ~w]): array[z | (+ ~w 0)] := ? =>
    = n 0n : a
    _ : descend (- n 1n) a
answer := descend 24n (form [2n] [11z 12z])
!^ =>
    ! print (,. answer)
"#;

const PARTIAL: &str = r#"erase(a: array[z]): array[z] := a
combine(a: array[z | ~n], b: array[z | ~n]): array[z | (+ ~n 0)] := + a b
prefix := @ &combine (erase (form [2n] [10z 20z]))
!^ =>
    ! print (@ prefix (erase (form [2n] [2z 3z])))
    ! print (@ prefix (erase (form [1n] [4z])))
"#;

fn plan(parsed: &Program) -> Prepared<'_> {
    prepare(parsed, Mode::Script).unwrap()
}

#[derive(Debug, Eq, PartialEq)]
struct Observed {
    stdout: Vec<u8>,
    exit: Result<u8, Error>,
}

fn run(program: &Prepared<'_>, vm: bool, options: RuntimeOptions, poll: Option<usize>) -> Observed {
    let mut stdout = Vec::new();
    let exit = with_registrum(vm, || match poll {
        Some(wait) => during_poll_countdown(wait, || {
            program.run_with_host_cancellation(
                &mut FsInput,
                &mut std::io::empty(),
                &[],
                &mut stdout,
                options,
                &CancellationToken::new(),
            )
        }),
        None => program.run_with_host_options(
            &mut FsInput,
            &mut std::io::empty(),
            &[],
            &mut stdout,
            options,
        ),
    })
    .map(|output| output.status);
    Observed { stdout, exit }
}

fn options(optimize: bool) -> RuntimeOptions {
    RuntimeOptions {
        optimize,
        ..RuntimeOptions::default()
    }
}

fn compare(program: &Prepared<'_>, options: RuntimeOptions, poll: Option<usize>) -> Observed {
    let reference = run(program, false, options, poll);
    assert_eq!(
        reference,
        run(program, true, options, poll),
        "options {options:?}; poll {poll:?}"
    );
    reference
}

fn assert_tail_return_order(mut fault_sites: Vec<usize>) {
    fault_sites.dedup();
    // Each span is also visited during descent, so anchor the test after the
    // leaf has begun evaluating its arithmetic, and require return order.
    let tail = [
        NESTED.find("+ a 1z").unwrap(),
        NESTED.find("leaf a").unwrap(),
        NESTED.find("middle a").unwrap(),
        NESTED.find("outer (form").unwrap(),
    ];
    assert!(
        fault_sites.windows(tail.len()).any(|sites| sites == tail),
        "missing source-ordered return checkpoints {tail:?} in {fault_sites:?}"
    );
}

fn checkpoint_faults(observations: impl Iterator<Item = Observed>, message: &str) -> Vec<usize> {
    let mut faults = Vec::new();
    for observation in observations {
        match observation.exit {
            Ok(status) => {
                assert_eq!(status, 0);
                assert_eq!(observation.stdout, b"[12 13]\n");
                return faults;
            }
            Err(error) => {
                assert_eq!(error.message, message);
                if observation.stdout.is_empty() {
                    faults.push(error.start);
                } else {
                    // An interrupted print may publish a prefix (even just
                    // before its newline), but it must never replay.
                    assert!(b"[12 13]\n".starts_with(&observation.stdout));
                }
            }
        }
    }
    panic!("shape fixture never completed");
}

#[test]
fn mensura_v_pending_tail_guards_unwind_with_authored_work_fault_spans() {
    let parsed = parse(NESTED).unwrap();
    let program = plan(&parsed);
    for optimize in [false, true] {
        let observations = (1..128).map(|max_work| {
            let mut policy = options(optimize);
            policy.resources.max_work = max_work;
            compare(&program, policy, None)
        });
        assert_tail_return_order(checkpoint_faults(
            observations,
            "R0001: prototype execution limit exhausted",
        ));
    }
}

#[test]
fn mensura_v_pending_tail_guards_poll_without_replaying_or_publishing() {
    let parsed = parse(NESTED).unwrap();
    let program = plan(&parsed);
    for optimize in [false, true] {
        let observations = (0..256).map(|poll| compare(&program, options(optimize), Some(poll)));
        assert_tail_return_order(checkpoint_faults(
            observations,
            "R0001: execution cancelled",
        ));
    }
}

#[test]
fn mensura_v_pending_shape_depth_and_synchronous_argument_fault_are_distinct() {
    let parsed_deep = parse(DEPTH).unwrap();
    let parsed_partial = parse(PARTIAL).unwrap();
    let deep = plan(&parsed_deep);
    let partial = plan(&parsed_partial);
    for optimize in [false, true] {
        let defaults = options(optimize);
        assert_eq!(
            compare(&deep, defaults, None),
            Observed {
                stdout: b"[11 12]\n".to_vec(),
                exit: Ok(0)
            }
        );

        let mut bounded = defaults;
        bounded.resources.max_depth = 12;
        let rejected = compare(&deep, bounded, None);
        let error = rejected.exit.unwrap_err();
        assert_eq!(
            error.message,
            "R0001: pending result shape checks exceed the configured depth limit"
        );
        assert_eq!(error.start, DEPTH.find("descend (- n 1n)").unwrap());
        assert!(rejected.stdout.is_empty());

        let rejected = compare(&partial, defaults, None);
        let error = rejected.exit.unwrap_err();
        assert_eq!(
            error.message,
            "R0001: array argument 2 axis 1 dimension mismatch: expected 2, got 1"
        );
        assert_eq!(error.start, PARTIAL.rfind("(@ prefix").unwrap());
        assert_eq!(rejected.stdout, b"array [2] [12 23]\n");
    }
}

#[test]
fn mensura_v_authored_exact_fault_precedes_pending_shape_checks() {
    const SOURCE: &str = r#"scale(a: array[z | ~n]): array[z | (+ ~n 0)] := * a 8z
relay(a: array[z | ~n]): array[z | (+ ~n 0)] := scale a
answer := relay (form [1n] [8z])
!^ =>
    ! print (,. answer)
"#;
    let parsed = parse(SOURCE).unwrap();
    let program = plan(&parsed);
    for optimize in [false, true] {
        let mut bounded = options(optimize);
        bounded.resources.max_exact_bits = 6;
        let rejected = compare(&program, bounded, None);
        let error = rejected.exit.unwrap_err();
        assert_eq!(
            error.message,
            "R0001: exact numeric resource bit limit exceeded"
        );
        assert_eq!(error.start, SOURCE.find("* a 8z").unwrap());
        assert!(rejected.stdout.is_empty());
    }
}

#[test]
fn mensura_v_wrong_dynamic_result_blames_inner_guard_before_publication() {
    const SOURCE: &str = r#"dynamic(a: array[z | ~n], f: array[z] -> array[z]): array[z | (+ ~n 0)] := @ f a
shorten(a: array[z]): array[z] := form [1n] [7z]
through(a: array[z | ~n]): array[z | (+ ~n 0)] := dynamic a &shorten
!^ =>
    ! print "before"
    ! print (@ &through (form [2n] [8z 9z]))
    ! print "after"
"#;
    let parsed = parse(SOURCE).unwrap();
    let program = plan(&parsed);
    for optimize in [false, true] {
        let rejected = compare(&program, options(optimize), None);
        let error = rejected.exit.unwrap_err();
        assert_eq!(
            error.message,
            "R0001: array result axis 1 dimension mismatch: expected 2, got 1"
        );
        assert_eq!(error.start, SOURCE.find("dynamic a &shorten").unwrap());
        assert_eq!(rejected.stdout, b"before\n");
    }
}
