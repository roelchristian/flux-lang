//! VM-owned dispatch of an independently verified, callback-free host leaf.
use super::{error, invariant, measure::Event, Eval, R};
use crate::{
    hir::{executable::HostLeafSite, Span},
    hir_eval::{native, Action, V},
};

pub(super) fn construct(eval: &mut Eval<'_>, site: HostLeafSite, span: Span) -> R<V> {
    let program = eval.p;
    eval.core(
        site.operation,
        Vec::new(),
        &program.node(site.operand).ty,
        None,
        None,
        span,
    )
}

pub(super) fn force(eval: &mut Eval<'_>, site: HostLeafSite, value: V, span: Span) -> R<V> {
    // Match the checked core Execute charge and the authored active-effect
    // and force guards after evaluation of the checked operand.
    eval.tick(span)?;
    if eval.effects == 0 {
        return Err(error(
            span,
            "execution is only permitted inside an effect block",
        ));
    }
    let V::Action(action) = value else {
        return Err(invariant(span, "verified host leaf lost its action value"));
    };
    if !matches!(action.as_ref(), Action::Library(op, args) if *op == site.operation && args.is_empty())
    {
        return Err(invariant(
            span,
            "verified host leaf lost its checked operation",
        ));
    }
    eval.before_force(span)?;
    eval.record(Event::VmHostLeafEntered);
    #[cfg(test)]
    tests::ATTEMPTS.set(tests::ATTEMPTS.get() + 1);
    // The shared guarded adapter checks actual grants for this run. A
    // denied or cancelled operation returns here; there is no fallback.
    let result = native::apply_action(&action, eval, span)
        .ok_or_else(|| invariant(span, "verified host leaf has no runtime adapter"))??;
    crate::hir_eval::cancellation::checkpoint(span)?;
    eval.record(Event::VmHostLeafReturned);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use crate::{
        hir_eval,
        parser::parse,
        semantic::{prepare, Mode},
        CancellationToken, FsInput, HostCapabilities, HostCapability, HostEnvironment,
        RuntimeOptions,
    };
    use std::cell::Cell;

    thread_local! {
        pub(super) static ATTEMPTS: Cell<usize> = const { Cell::new(0) };
    }

    #[test]
    fn real_process_id_force_checks_current_grants_and_does_not_replay_on_cancellation() {
        let id = std::process::id();
        let source = format!("<< sys\n! =>\n    pid := ! sys.pid\n    ? (= pid {id}n) 42n 41n\n");
        let force_span = source.find("! sys.pid").unwrap();
        let parsed = parse(&source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let grant = HostCapabilities::NONE.with(HostCapability::ProcessId);
        for optimize in [false, true] {
            let execute = |vm, capabilities, cutoff| {
                let mut input = FsInput;
                let mut stdin = std::io::empty();
                let mut stdout = Vec::new();
                let token = CancellationToken::new();
                let host = HostEnvironment {
                    files: &mut input,
                    stdin: &mut stdin,
                    arguments: &[],
                    stdout: &mut stdout,
                    capabilities,
                };
                let options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                ATTEMPTS.set(0);
                let result = hir_eval::with_registrum(vm, || match cutoff {
                    None => prepared.run_in_host(host, options),
                    Some(cutoff) => {
                        hir_eval::cancellation::with_host_leaf_poll_cutoff(cutoff, || {
                            prepared.run_in_host_cancellation(host, options, &token)
                        })
                    }
                });
                (
                    result.map(|value| value.status),
                    stdout,
                    token.is_cancelled(),
                    ATTEMPTS.get(),
                )
            };
            let old_denied = execute(false, HostCapabilities::NONE, None);
            let vm_denied = execute(true, HostCapabilities::NONE, None);
            assert_eq!(old_denied.0, vm_denied.0);
            let denial = vm_denied.0.unwrap_err();
            assert_eq!(denial.message, "R0001: host capability denied: process ID");
            assert_eq!(denial.start, force_span);
            assert_eq!(vm_denied.3, 1); // reaches the guard, but it denies the call
            assert!(vm_denied.1.is_empty());
            assert_eq!(execute(true, grant, None), (Ok(42), vec![], false, 1));
            assert_eq!(
                execute(true, HostCapabilities::NONE, None).0.unwrap_err(),
                denial
            );

            let mut reached_post_force = false;
            for cutoff in 0..64 {
                let old = execute(false, grant, Some(cutoff));
                let vm = execute(true, grant, Some(cutoff));
                assert_eq!(
                    (&old.0, &old.1, old.2),
                    (&vm.0, &vm.1, vm.2),
                    "poll {cutoff}"
                );
                assert!(
                    vm.3 <= 1,
                    "the native adapter must not replay on poll {cutoff}"
                );
                match vm.0 {
                    Ok(exit) => {
                        assert_eq!(exit, 42);
                        assert_eq!(vm.3, 1);
                        assert!(
                            reached_post_force,
                            "the sweep never cancelled at the force after dispatch"
                        );
                        break;
                    }
                    Err(error) => {
                        assert_eq!(error.message, "R0001: execution cancelled");
                        if error.start == force_span && vm.3 == 1 {
                            reached_post_force = true;
                        }
                    }
                }
                assert!(cutoff < 63, "the controlled force never completed");
            }
        }
    }

    #[test]
    fn genuine_host_leaf_exact_numeric_guard_keeps_the_force_span() {
        let id = std::process::id();
        if id < 2 {
            // The minimum legal bit allowance is one.
            return;
        }
        let source = "<< sys\n! =>\n    pid := ! sys.pid\n    ()\n";
        let parsed = parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let mut options = RuntimeOptions::default();
        options.resources.max_exact_bits = u64::from(id.ilog2());
        let grant = HostCapabilities::NONE.with(HostCapability::ProcessId);
        let execute = |vm| {
            hir_eval::with_registrum(vm, || {
                prepared.run_in_host(
                    HostEnvironment {
                        files: &mut FsInput,
                        stdin: &mut std::io::empty(),
                        arguments: &[],
                        stdout: &mut Vec::new(),
                        capabilities: grant,
                    },
                    options,
                )
            })
            .unwrap_err()
        };
        let old = execute(false);
        assert_eq!(old, execute(true));
        assert!(
            old.message.contains("exact numeric resource bit limit"),
            "{old:?}"
        );
        assert_eq!(old.start, source.find("! sys.pid").unwrap());
    }
}
