//! Cooperative host cancellation. A token belongs to one explicit execution;
//! nested executions install and restore their own control policy.
use super::{error, NumericResult, Span, R};
use std::{
    cell::{Cell, RefCell},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Instant,
};

pub(super) const CANCELLED: &str = "execution cancelled";

/// Shared, one-way cancellation signal for a controlled Flux execution.
///
/// Cancel from another thread or from an injected host callback. Cancellation
/// is cooperative: it does not interrupt an in-progress synchronous host
/// call, roll back completed effects, or become a Flux result value.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<AtomicBool>, Option<Instant>);

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a one-way token that also cancels at a monotonic deadline.
    /// Like explicit cancellation, a deadline is observed only at runtime
    /// checkpoints and cannot interrupt an already blocked host call.
    pub fn with_deadline(deadline: Instant) -> Self {
        Self(Arc::new(AtomicBool::new(false)), Some(deadline))
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) || self.1.is_some_and(|deadline| Instant::now() >= deadline)
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<CancellationToken>> = const { RefCell::new(None) };
    #[cfg(test)]
    static CANCEL_IN_POLLS: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Deterministic test countdown using the existing real cancellation signal.
#[cfg(test)]
pub(super) fn during_poll_countdown<T>(cutoff: usize, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<usize>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CANCEL_IN_POLLS.set(self.0);
        }
    }
    let _restore = Restore(CANCEL_IN_POLLS.replace(Some(cutoff)));
    run()
}

pub(super) struct Scope(Option<CancellationToken>);

impl Scope {
    pub(super) fn enter(token: Option<&CancellationToken>) -> Self {
        Self(ACTIVE.replace(token.cloned()))
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.replace(self.0.take());
    }
}

fn is_controlled() -> bool {
    ACTIVE.with_borrow(Option::is_some)
}

pub(super) fn poll() -> NumericResult<()> {
    if ACTIVE.with_borrow(|token| {
        let Some(token) = token else {
            return false;
        };
        #[cfg(test)]
        CANCEL_IN_POLLS.with(|remaining| {
            if let Some(n) = remaining.get() {
                if n == 0 {
                    remaining.set(None);
                    token.cancel();
                } else {
                    remaining.set(Some(n - 1));
                }
            }
        });
        token.is_cancelled()
    }) {
        #[cfg(feature = "backend-audit")]
        super::record_cancellation_observed();
        Err(CANCELLED)
    } else {
        Ok(())
    }
}

pub(super) fn checkpoint(span: Span) -> R<()> {
    poll().map_err(|message| error(span, message))
}

/// Chunk checkpoints for generic kernels that reserve fuel up front. This
/// does not debit any additional work or change the computation order.
pub(super) struct Periodic(Option<Cell<u8>>);

impl Periodic {
    pub(super) fn new() -> Self {
        Self(is_controlled().then(|| Cell::new(0)))
    }

    pub(super) fn step(&self) -> NumericResult<()> {
        if let Some(count) = &self.0 {
            let at = count.get();
            count.set(at.wrapping_add(1));
            if at == 0 {
                return poll();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_deadline_uses_the_same_scoped_cooperative_checkpoints() {
        let expired = CancellationToken::with_deadline(Instant::now());
        let future =
            CancellationToken::with_deadline(Instant::now() + std::time::Duration::from_secs(3600));
        assert!(expired.clone().is_cancelled());
        assert!(!future.is_cancelled());
        {
            let _scope = Scope::enter(Some(&expired));
            assert_eq!(poll(), Err(CANCELLED));
            {
                let _reentrant = Scope::enter(Some(&future));
                assert_eq!(poll(), Ok(()));
            }
            assert_eq!(poll(), Err(CANCELLED));
        }
        assert_eq!(poll(), Ok(()));
        future.cancel();
        assert!(future.is_cancelled());
    }

    #[test]
    fn controlled_tail_run_polls_after_many_activations() {
        use crate::{
            parser::parse,
            semantic::{prepare, Mode},
            FsInput, RuntimeOptions,
        };
        let source = r#"
loop(n:n, acc:n):n := ? =>
    = n 0n : acc
    _ : loop (- n 1n) (+ acc 1n)
!^ =>
    ! print loop 100000n 0n
"#;
        let parsed = parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let token = CancellationToken::new();
        let mut sink = Vec::new();
        let mut options = RuntimeOptions::default();
        options.resources.max_depth = 20;
        // No scheduler races: the test-only hook raises the same signal at
        // a deterministic checkpoint far beyond the depth limit.
        CANCEL_IN_POLLS.set(Some(4096));
        let result = prepared.run_with_host_cancellation(
            &mut FsInput,
            &mut std::io::empty(),
            &[],
            &mut sink,
            options,
            &token,
        );
        CANCEL_IN_POLLS.set(None);
        let error = result.unwrap_err();
        assert_eq!(error.message, "R0001: execution cancelled");
        assert!(source[error.start..].starts_with(|c: char| !c.is_whitespace()));
        assert!(sink.is_empty());
        assert!(token.is_cancelled());
    }

    #[test]
    fn controlled_stream_cancels_while_discarding_an_open_scan() {
        use crate::{
            parser::parse,
            semantic::{prepare, Mode},
            FsInput, RuntimeOptions,
        };
        let source = r#"<< "stream"
advance(x: n): n := + x 1n
input := stream.iterate &advance 1n
scanned := stream.scan &+ 0n input
skipped := stream.drop 20000n scanned
!^ =>
    ! print "before"
    ! print (stream.collect (stream.take 1n skipped))
"#;
        let parsed = parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let run = |optimize| {
            let token = CancellationToken::new();
            let mut sink = Vec::new();
            // Startup and the first print take only a few polls. Trigger at a
            // deterministic checkpoint while the terminal is still skipping.
            CANCEL_IN_POLLS.set(Some(4096));
            let error = prepared
                .run_with_host_cancellation(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut sink,
                    RuntimeOptions {
                        optimize,
                        ..Default::default()
                    },
                    &token,
                )
                .unwrap_err();
            CANCEL_IN_POLLS.set(None);
            assert_eq!(error.message, "R0001: execution cancelled");
            assert_eq!(sink, b"before\n");
            assert!(token.is_cancelled());
            error.start
        };
        assert_eq!(run(false), run(true));
    }

    #[test]
    fn staged_native_window_leaves_keep_every_controlled_checkpoint() {
        use crate::{
            parser::parse,
            semantic::{prepare, Mode},
            FsInput, RuntimeOptions,
        };
        let source = r#"xs : [z] := [0z 1z 2z 3z 4z]
!^ =>
    ! print "before"
    ! print (@[ &# xs)
    ! print (@][ 2n &+/ xs)
"#;
        let parsed = parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let run = |optimize, cutoff| {
            CANCEL_IN_POLLS.set(Some(cutoff));
            let token = CancellationToken::new();
            let mut sink = Vec::new();
            let result = prepared.run_with_host_cancellation(
                &mut FsInput,
                &mut std::io::empty(),
                &[],
                &mut sink,
                RuntimeOptions {
                    optimize,
                    ..Default::default()
                },
                &token,
            );
            CANCEL_IN_POLLS.set(None);
            (sink, result.err().map(|err| (err.start, err.message)))
        };
        let mut cancelled_after_first_effect = false;
        for cutoff in 0..256 {
            let ordinary = run(false, cutoff);
            assert_eq!(ordinary, run(true, cutoff), "checkpoint {cutoff}");
            if ordinary.1.is_none() {
                assert!(cancelled_after_first_effect);
                assert_eq!(ordinary.0, b"before\n[1 2 3 4 5]\n[1 5 4]\n");
                return;
            }
            cancelled_after_first_effect |= ordinary.0.starts_with(b"before\n");
        }
        panic!("the small admitted specimen never ran to completion");
    }

    #[test]
    fn pondus_ordering_preserves_lift_and_permutation_cancellation_checkpoints() {
        use crate::{
            hir_eval::with_registrum,
            parser::parse,
            semantic::{prepare, Mode},
            FsInput, RuntimeOptions,
        };

        let source = include_str!("../../tests/fixtures/sorting/cancellation-order.flx");
        let parsed = parse(source).unwrap();
        let program = prepare(&parsed, Mode::Script).unwrap();
        let run = |vm, cutoff| {
            CANCEL_IN_POLLS.set(Some(cutoff));
            let token = CancellationToken::new();
            let mut output = Vec::new();
            let result = with_registrum(vm, || {
                program.run_with_host_cancellation(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut output,
                    RuntimeOptions::default(),
                    &token,
                )
            });
            CANCEL_IN_POLLS.set(None);
            (output, result.err())
        };
        let mut lift = false;
        let mut grade = false;
        for cutoff in 0..256 {
            let observed = run(false, cutoff);
            assert_eq!(observed, run(true, cutoff), "poll cutoff {cutoff}");
            let (output, failure) = observed;
            let Some(failure) = failure else {
                assert!(lift && grade);
                assert_eq!(output, b"before\n[0b 1b 0b]\n[2 1 3]\n");
                return;
            };
            assert_eq!(failure.message, format!("R0001: {CANCELLED}"));
            lift |= source[failure.start..].starts_with("(< keys bravo)") && output == b"before\n";
            grade |= source[failure.start..].starts_with("(arr.grade &. keys)")
                && output == b"before\n[0b 1b 0b]\n";
        }
        panic!("controlled ordering specimen did not run to completion");
    }

    #[test]
    fn registrum_cancels_at_the_same_scalar_checkpoint_as_the_reference() {
        use crate::{
            parser::parse,
            semantic::{prepare, Mode},
            FsInput, RuntimeOptions,
        };
        let source = r#"
loop(n:n, acc:n):n := ? =>
    = n 0n : acc
    _ : loop (- n 1n) (+ acc 1n)
!^ =>
    ! print "before"
    ! print loop 1000n 0n
"#;
        let parsed = parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let run = |vm, cutoff| {
            crate::hir_eval::with_registrum(vm, || {
                CANCEL_IN_POLLS.set(Some(cutoff));
                let token = CancellationToken::new();
                let mut sink = Vec::new();
                let result = prepared.run_with_host_cancellation(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut sink,
                    RuntimeOptions::default(),
                    &token,
                );
                CANCEL_IN_POLLS.set(None);
                let failure = result.unwrap_err();
                assert!(token.is_cancelled());
                assert_eq!(failure.message, "R0001: execution cancelled");
                (sink, failure)
            })
        };
        for cutoff in [0, 12, 45, 60, 391, 1024, 4096] {
            assert_eq!(run(false, cutoff), run(true, cutoff), "poll {cutoff}");
        }
        assert_eq!(run(true, 4096).0, b"before\n");
    }

    #[test]
    fn closed_root_suspension_cancellation_matches_every_controlled_poll() {
        use crate::{
            semantic::{prepare, Mode},
            FsInput, RuntimeOptions,
        };
        let parsed = crate::parser::parse("! =>\n    + 20n 22n\n").unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let execute = |enable, cutoff| {
            crate::hir_eval::with_registrum(enable, || {
                CANCEL_IN_POLLS.set(Some(cutoff));
                let token = CancellationToken::new();
                let mut output = Vec::new();
                let result = prepared.run_with_host_cancellation(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut output,
                    RuntimeOptions::default(),
                    &token,
                );
                CANCEL_IN_POLLS.set(None);
                let observation = result.map(|result| result.status);
                (output, observation, token.is_cancelled())
            })
        };
        for cutoff in 0..32 {
            let reference = execute(false, cutoff);
            assert_eq!(reference, execute(true, cutoff), "root poll {cutoff}");
            assert!(reference.0.is_empty());
            if reference.1.is_ok() {
                assert_eq!(reference.1.unwrap(), 42);
                assert!(
                    cutoff >= 7,
                    "must reach construction, forcing and tail polls"
                );
                return;
            }
            assert_eq!(
                reference.1.unwrap_err().message,
                "R0001: execution cancelled"
            );
            assert!(reference.2);
        }
        panic!("closed root never completed");
    }

    #[test]
    fn closed_root_local_tail_cancellation_follows_only_the_selected_arm() {
        use crate::{
            semantic::{prepare, Mode},
            FsInput, RuntimeOptions,
        };
        let false_arm = "! =>\n    base := 42n\n    ? (= base 41n) (// 1n 0n) base\n";
        for source in [
            include_str!("../../benchmarks/qualification/transitus/root-branch.flx"),
            false_arm,
        ] {
            let parsed = crate::parser::parse(source).unwrap();
            let prepared = prepare(&parsed, Mode::Script).unwrap();
            for optimize in [false, true] {
                let run = |enable, cutoff| {
                    crate::hir_eval::with_registrum(enable, || {
                        CANCEL_IN_POLLS.set(Some(cutoff));
                        let token = CancellationToken::new();
                        let mut output = Vec::new();
                        let result = prepared.run_with_host_cancellation(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            &token,
                        );
                        CANCEL_IN_POLLS.set(None);
                        (
                            result.map(|value| value.status),
                            output,
                            token.is_cancelled(),
                        )
                    })
                };
                let mut completed = false;
                for cutoff in 0..32 {
                    let reference = run(false, cutoff);
                    assert_eq!(
                        reference,
                        run(true, cutoff),
                        "poll {cutoff}, optimize={optimize}"
                    );
                    assert!(reference.1.is_empty());
                    match reference.0 {
                        Ok(status) => {
                            assert_eq!(status, 42);
                            assert!(cutoff >= 9);
                            completed = true;
                            break;
                        }
                        Err(error) => {
                            assert_eq!(error.message, "R0001: execution cancelled");
                            assert!(reference.2);
                        }
                    }
                }
                assert!(completed, "the selected arm never completed");
            }
        }
    }

    #[test]
    fn ordinary_suspension_cancellation_matches_the_second_force_and_return() {
        use crate::{
            semantic::{prepare, Mode},
            FsInput, RuntimeOptions,
        };
        let source =
            include_str!("../../benchmarks/qualification/transitus/ordinary-suspension.flx");
        let parsed = crate::parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let execute = |enabled, cutoff| {
            crate::hir_eval::with_registrum(enabled, || {
                CANCEL_IN_POLLS.set(Some(cutoff));
                let token = CancellationToken::new();
                let mut output = Vec::new();
                let result = prepared.run_with_host_cancellation(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut output,
                    RuntimeOptions::default(),
                    &token,
                );
                CANCEL_IN_POLLS.set(None);
                (
                    result.map(|result| result.status),
                    output,
                    token.is_cancelled(),
                )
            })
        };
        for cutoff in 0..64 {
            let reference = execute(false, cutoff);
            assert_eq!(reference, execute(true, cutoff), "force poll {cutoff}");
            assert!(reference.1.is_empty());
            match reference.0 {
                Ok(status) => {
                    assert_eq!(status, 42);
                    assert!(cutoff >= 24, "must reach both forces and returns");
                    return;
                }
                Err(error) => {
                    assert_eq!(error.message, "R0001: execution cancelled");
                    assert!(reference.2);
                }
            }
        }
        panic!("the re-forced suspension never completed");
    }

    #[test]
    fn direct_scalar_recovery_polls_only_the_reached_handler() {
        use crate::{
            semantic::{prepare, Mode},
            FsInput, RuntimeOptions,
        };
        let inputs = [
            include_str!("../../benchmarks/qualification/transitus/root-recovery.flx"),
            "! =>\n    wrapped:n^n := ^1 42n\n    ^= wrapped =>\n        _ : // 1n 0n\n",
        ];
        let mut polls = Vec::new();
        for source in inputs {
            let parsed = crate::parser::parse(source).unwrap();
            let prepared = prepare(&parsed, Mode::Script).unwrap();
            let execute = |enabled, cutoff| {
                crate::hir_eval::with_registrum(enabled, || {
                    CANCEL_IN_POLLS.set(Some(cutoff));
                    let token = CancellationToken::new();
                    let result = prepared.run_with_host_cancellation(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut Vec::new(),
                        RuntimeOptions::default(),
                        &token,
                    );
                    CANCEL_IN_POLLS.set(None);
                    (result.map(|output| output.status), token.is_cancelled())
                })
            };
            let reached = (0..40)
                .find(|cutoff| {
                    let reference = execute(false, *cutoff);
                    assert_eq!(reference, execute(true, *cutoff), "recovery poll {cutoff}");
                    if let Err(error) = reference.0 {
                        assert_eq!(error.message, "R0001: execution cancelled");
                        assert!(reference.1);
                        false
                    } else {
                        assert_eq!(reference.0.unwrap(), 42);
                        true
                    }
                })
                .expect("the recovery should complete under the bounded poll schedule");
            polls.push(reached);
        }
        assert!(
            polls[0] > polls[1],
            "a successful Result must not poll the handler"
        );
    }

    #[test]
    fn pending_vm_tuple_children_observe_the_reference_cancellation_order() {
        use crate::{
            semantic::{prepare, Mode},
            FsInput, RuntimeOptions,
        };
        let source = include_str!("../../tests/fixtures/transitus/tuple.flx");
        let parsed = crate::parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let execute = |enabled, cutoff| {
            crate::hir_eval::with_registrum(enabled, || {
                CANCEL_IN_POLLS.set(Some(cutoff));
                let token = CancellationToken::new();
                let mut output = Vec::new();
                let result = prepared.run_with_host_cancellation(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut output,
                    RuntimeOptions::default(),
                    &token,
                );
                CANCEL_IN_POLLS.set(None);
                (
                    result.map(|result| result.status),
                    output,
                    token.is_cancelled(),
                )
            })
        };
        let mut reached_success = false;
        for cutoff in 0..96 {
            let reference = execute(false, cutoff);
            assert_eq!(reference, execute(true, cutoff), "tuple poll {cutoff}");
            if reference.0.is_ok() {
                assert_eq!(reference.1, b"((6, 15), 4)\n21\n");
                reached_success = true;
                break;
            }
            assert!(reference.2);
        }
        assert!(reached_success, "all cutoffs were cancelled");
    }

    #[test]
    fn ordinary_and_controlled_nested_scopes_restore_the_outer_signal() {
        let outer = CancellationToken::new();
        let inner = CancellationToken::new();
        let _outer = Scope::enter(Some(&outer));
        outer.cancel();
        assert_eq!(poll(), Err(CANCELLED));
        {
            let _ordinary = Scope::enter(None);
            assert_eq!(poll(), Ok(()));
            {
                let _inner = Scope::enter(Some(&inner));
                assert_eq!(poll(), Ok(()));
                inner.clone().cancel();
                assert_eq!(poll(), Err(CANCELLED));
            }
            assert_eq!(poll(), Ok(()));
        }
        assert_eq!(poll(), Err(CANCELLED));
    }
}

#[cfg(test)]
#[path = "cancellation/pondus_tests.rs"]
mod pondus_tests;

#[cfg(test)]
#[path = "cancellation/mensura_return_tests.rs"]
mod mensura_return_tests;
