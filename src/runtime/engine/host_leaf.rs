//! VM-owned dispatch of an independently verified, callback-free host leaf.
use super::{error, invariant, measure::Event, Eval, R};
use crate::{
    hir::{executable::HostLeafSite, CoreOp, Span},
    hir_eval::{data_exchange::Format, effects, native, Action, V},
};

pub(super) fn construct(eval: &mut Eval<'_>, site: HostLeafSite, span: Span) -> R<V> {
    let program = eval.p;
    eval.record(Event::VmNativeHostConstructorCall);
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
    execute_with_probe(eval, &action, span, || {
        #[cfg(test)]
        tests::ATTEMPTS.set(tests::ATTEMPTS.get() + 1);
    })
}

/// Exhaustive native force kinds. Retaining an authored callable, context
/// cursor or data-fold callback never makes that action a host leaf.
pub(super) fn operation(action: &Action) -> Option<CoreOp> {
    use CoreOp::*;
    let operation = match action {
        Action::IoRead(_) => IoRead,
        Action::IoWrite(..) => IoWrite,
        Action::IoExists(_) => IoExists,
        Action::IoPrint(_) => IoPrint,
        Action::CsvRead(..) => CsvRead,
        Action::CsvWrite(..) => CsvWrite,
        Action::DataRead(Format::Arrow, ..) => ArrowRead,
        Action::DataRead(Format::Parquet, ..) => ParquetRead,
        Action::DataWrite(Format::Arrow, ..) => ArrowWrite,
        Action::DataWrite(Format::Parquet, ..) => ParquetWrite,
        Action::Library(operation, args) => match (operation, args.as_slice()) {
            (ReadLine | SysArgs | SysPid | ClockNow | ClockMonotonic, [])
            | (FsList | FsMkdir | SysEnv, [V::String(_)]) => *operation,
            _ => return None,
        },
        Action::Context(_) | Action::Block { .. } | Action::DataFold(_) => return None,
    };
    operation
        .native_host_effect()
        .filter(|effect| effect.complete)
        .map(|_| operation)
}

/// The caller owns Execute's work/effect/destination checks. All force
/// routes share the original pre-check, live grants and post-I/O poll once.
pub(super) fn execute(eval: &mut Eval<'_>, action: &Action, span: Span) -> R<V> {
    execute_with_probe(eval, action, span, || {})
}

fn execute_with_probe(
    eval: &mut Eval<'_>,
    action: &Action,
    span: Span,
    entered: impl FnOnce(),
) -> R<V> {
    operation(action)
        .ok_or_else(|| invariant(span, "action has no callback-free native host protocol"))?;
    eval.before_force(span)?;
    eval.record(Event::VmHostLeafEntered);
    entered();
    // The shared guarded adapter checks actual grants for this run. A
    // denied or cancelled operation returns here; there is no fallback.
    let result = effects::apply_action(action, eval, span)
        .or_else(|| native::apply_action(action, eval, span))
        .ok_or_else(|| invariant(span, "verified host leaf has no runtime adapter"))??;
    crate::hir_eval::cancellation::checkpoint(span)?;
    eval.record(Event::VmHostLeafReturned);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use crate::{
        hir::ExecutionIr,
        hir_eval,
        parser::parse,
        semantic::{prepare, Mode},
        CancellationToken, ExecutionBackend as Backend, FsInput, HostCapabilities, HostCapability,
        HostEnvironment, RuntimeOptions,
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
                    Some(cutoff) => hir_eval::cancellation::during_poll_countdown(cutoff, || {
                        prepared.run_in_host_cancellation(host, options, &token)
                    }),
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

    #[test]
    fn arguments_leaf_uses_fresh_injected_values_and_checks_force_time_grants() {
        let source = include_str!("../../../tests/fixtures/effects/control/host-arguments.flx");
        let parsed = parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let ir = ExecutionIr::admit(prepared.hir()).unwrap();
        let force_span = source.find("! sys.args").unwrap();
        let console = HostCapabilities::NONE.with(HostCapability::ConsoleOutput);
        let allowed = console.with(HostCapability::Arguments);
        let args = ["alpha".to_owned(), "βeta".to_owned(), String::new()];
        let expected = "[alpha βeta ]\n".as_bytes();
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let execute =
                |backend: Backend, grants, arguments: &[String], cutoff: Option<usize>| {
                    let mut stdout = Vec::new();
                    let token = CancellationToken::new();
                    let host = HostEnvironment {
                        files: &mut FsInput,
                        stdin: &mut std::io::empty(),
                        arguments,
                        stdout: &mut stdout,
                        capabilities: grants,
                    };
                    ATTEMPTS.set(0);
                    let run = || {
                        hir_eval::run_admitted_in_host(ir, host, options, cutoff.map(|_| &token))
                    };
                    let result = backend.during(|| match cutoff {
                        None => run(),
                        Some(polls) => hir_eval::cancellation::during_poll_countdown(polls, run),
                    });
                    (
                        result.map(|out| out.status),
                        stdout,
                        token.is_cancelled(),
                        ATTEMPTS.get(),
                    )
                };
            let old_denied = execute(Backend::Hir, console, &args, None);
            let vm_denied = execute(Backend::Vm, console, &args, None);
            assert_eq!(old_denied.0, vm_denied.0);
            let error = vm_denied.0.unwrap_err();
            assert_eq!(error.start, force_span);
            assert_eq!(error.message, "R0001: host capability denied: arguments");
            assert!(vm_denied.1.is_empty());
            assert_eq!(vm_denied.3, 1);

            for arguments in [&args[..], &[], &args[..]] {
                let hir = execute(Backend::Hir, allowed, arguments, None);
                let vm = execute(Backend::Vm, allowed, arguments, None);
                assert_eq!(hir.0, vm.0);
                assert_eq!(hir.1, vm.1);
                assert_eq!(vm.0, Ok(0));
                assert_eq!(
                    vm.1,
                    if arguments.is_empty() {
                        b"[]\n"
                    } else {
                        expected
                    }
                );
                assert_eq!(vm.3, 1);
            }

            let mut post_force = false;
            let mut completed = false;
            for cutoff in 0..128 {
                let hir = execute(Backend::Hir, allowed, &args, Some(cutoff));
                let vm = execute(Backend::Vm, allowed, &args, Some(cutoff));
                assert_eq!(
                    (&hir.0, &hir.1, hir.2),
                    (&vm.0, &vm.1, vm.2),
                    "poll {cutoff}"
                );
                assert!(vm.3 <= 1, "the arguments adapter may never replay");
                match vm.0 {
                    Ok(0) => {
                        completed = true;
                        break;
                    }
                    Ok(status) => panic!("unexpected status {status}"),
                    Err(error) => {
                        assert_eq!(error.message, "R0001: execution cancelled");
                        if vm.3 == 1 && error.start == force_span {
                            assert!(vm.1.is_empty());
                            post_force = true;
                        }
                    }
                }
            }
            assert!(completed, "the controlled script did not finish");
            assert!(
                post_force,
                "the controlled run did not cancel at the post-force poll"
            );

            let mut stdout = Vec::new();
            let (result, metrics, _) = Backend::Vm
                .during(|| {
                    prepared.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &args,
                        &mut stdout,
                        options,
                        false,
                    )
                })
                .unwrap();
            assert_eq!(result.status, 0);
            assert_eq!(stdout, expected);
            assert_eq!(metrics.hir_dispatches, 0);
            assert_eq!(metrics.hir_root_action_entries, 0);
            assert_eq!(metrics.vm_host_leaf_entered, 2);
            assert_eq!(metrics.vm_host_leaf_returned, 2);

            let profile = |backend: Backend| {
                let mut out = Vec::new();
                let (result, metrics) = backend
                    .during(|| {
                        prepared.run_with_host_resource_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &args,
                            &mut out,
                            options,
                        )
                    })
                    .unwrap();
                assert_eq!(result.status, 0);
                assert_eq!(out, expected);
                (
                    metrics.work_units,
                    metrics.input_bytes,
                    metrics.output_bytes,
                )
            };
            let hir = profile(Backend::Hir);
            assert_eq!(profile(Backend::Vm), hir);
            assert_eq!((hir.1, hir.2), (0, expected.len() as u64));
        }
    }

    #[test]
    fn wall_clock_leaf_preserves_typed_denial_order_exactness_and_cancellation() {
        use crate::{OpenedInput, RuntimeInput};
        use std::{
            cell::RefCell,
            io::{self, Write},
            rc::Rc,
        };

        #[derive(Debug, Eq, PartialEq, Clone)]
        enum Event {
            Observe,
            Write(Vec<u8>),
        }

        type Trace = Rc<RefCell<Vec<Event>>>;

        struct Clock<'a> {
            trace: Trace,
            cancel: Option<&'a CancellationToken>,
        }
        impl RuntimeInput for Clock<'_> {
            fn open(&mut self, _: &str) -> io::Result<OpenedInput> {
                panic!("wall clock must not open input");
            }

            fn wall_clock_ns(&mut self) -> io::Result<i128> {
                self.trace.borrow_mut().push(Event::Observe);
                if let Some(token) = self.cancel {
                    token.cancel();
                }
                Ok(-10_001)
            }
        }

        struct Console(Trace);
        impl Write for Console {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.borrow_mut().push(Event::Write(bytes.to_vec()));
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let source = include_str!("../../../tests/fixtures/effects/control/host-clock-now.flx");
        let parsed = parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let ir = ExecutionIr::admit(prepared.hir()).unwrap();
        let force_span = source.find("! clock.now").unwrap();
        let prefix_span = source.find("! print \"before\"").unwrap();
        let output = HostCapabilities::NONE.with(HostCapability::ConsoleOutput);
        let clock = HostCapabilities::NONE.with(HostCapability::Clock);
        let grants = output.with(HostCapability::Clock);
        let emit = |line: &str| {
            [
                Event::Write(line.as_bytes().to_vec()),
                Event::Write(vec![b'\n']),
            ]
        };
        let prefix = emit("before");
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let observe = |backend: Backend, capabilities, exact_bits, cancels| {
                let trace = Trace::default();
                let token = CancellationToken::new();
                let mut opts = options;
                opts.resources.max_exact_bits = exact_bits;
                let mut files = Clock {
                    trace: trace.clone(),
                    cancel: if cancels { Some(&token) } else { None },
                };
                ATTEMPTS.set(0);
                let outcome = backend.during(|| {
                    hir_eval::run_admitted_in_host(
                        ir,
                        HostEnvironment {
                            files: &mut files,
                            stdin: &mut io::empty(),
                            arguments: &[],
                            stdout: &mut Console(trace.clone()),
                            capabilities,
                        },
                        opts,
                        cancels.then_some(&token),
                    )
                });
                let events = trace.take();
                (
                    outcome.map(|value| value.status),
                    events,
                    token.is_cancelled(),
                    ATTEMPTS.get(),
                )
            };
            let both = |capabilities, exact_bits, cancels| {
                let hir = observe(Backend::Hir, capabilities, exact_bits, cancels);
                let vm = observe(Backend::Vm, capabilities, exact_bits, cancels);
                assert_eq!((&hir.0, &hir.1, hir.2), (&vm.0, &vm.1, vm.2));
                vm
            };
            let bits = options.resources.max_exact_bits;

            let (denied, events, _, attempts) = both(output, bits, false);
            assert_eq!(denied, Ok(0));
            assert_eq!(
                events,
                [prefix.clone(), emit("err denied clock.now")].concat()
            );
            assert_eq!(attempts, 1); // reaches the grant, not the clock provider

            let (ok, events, _, attempts) = both(grants, bits, false);
            assert_eq!(ok, Ok(0));
            let mut expected = prefix.to_vec();
            expected.push(Event::Observe);
            let mut success = expected.clone();
            success.extend(emit("ok -10001"));
            assert_eq!(events, success);
            assert_eq!(attempts, 1);

            let (earlier, events, _, attempts) = both(clock, 8, false);
            let error = earlier.unwrap_err();
            assert_eq!(error.start, prefix_span);
            assert!(error.message.contains("denied stdout"), "{error:?}");
            assert!(events.is_empty());
            assert_eq!(attempts, 0);

            let (exact_limit, events, _, attempts) = both(grants, 8, false);
            let error = exact_limit.unwrap_err();
            assert_eq!(error.start, force_span);
            assert!(error.message.contains("exact numeric resource bit limit"));
            assert_eq!(events, expected);
            assert_eq!(attempts, 1);

            let (stopped, events, cancelled, attempts) = both(grants, bits, true);
            let error = stopped.unwrap_err();
            assert_eq!(error.start, force_span);
            assert_eq!(error.message, "R0001: execution cancelled");
            assert!(cancelled);
            assert_eq!(events, expected);
            assert_eq!(attempts, 1);

            let trace = Trace::default();
            let (run, metrics, _) = Backend::Vm
                .during(|| {
                    prepared.run_with_host_execution_metrics(
                        &mut Clock {
                            trace: trace.clone(),
                            cancel: None,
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
            assert_eq!(trace.take(), success);
            assert_eq!(metrics.hir_dispatches, 0);
            assert_eq!(metrics.hir_root_action_entries, 0);
            assert_eq!(metrics.vm_host_leaf_entered, 3);
            assert_eq!(metrics.vm_host_leaf_returned, 3);
        }
    }
}
