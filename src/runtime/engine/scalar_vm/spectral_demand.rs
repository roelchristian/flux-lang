//! The shared matrix-free spectral cursor requests one checked callback at a
//! time. Only the owning machine can resume and publish this terminal.
use super::{
    super::call_args::CallArgs,
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::SpectralSite,
    hir_eval::{
        math::linear::{start_operator, OperatorPending, OperatorStep},
        resources::MemoryReservation,
    },
};

pub(super) struct SpectralPending {
    operator: OperatorPending,
    arguments: Option<MemoryReservation>,
}

impl SpectralPending {
    pub(super) fn accept(self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        step(
            self.operator.accept(eval, value)?,
            self.arguments,
            eval.backend,
        )
    }
}

fn step(
    next: OperatorStep,
    arguments: Option<MemoryReservation>,
    backend: ExecutionBackend,
) -> R<NativeStep> {
    Ok(match next {
        OperatorStep::Done(value) => NativeStep::Done(value),
        OperatorStep::Call { argument, pending } => {
            let (callback, signature, span) = pending.callback();
            let request = NativeRequest::checked(callback, signature, argument, span, backend)?;
            NativeStep::Call(
                request,
                NativePending::Spectral(SpectralPending {
                    operator: pending,
                    arguments,
                }),
            )
        }
    })
}

pub(super) fn prepare_spectral(
    eval: &mut Eval<'_>,
    args: &[V],
    arguments: Option<MemoryReservation>,
    span: Span,
) -> R<NativeStep> {
    // Match witnessed linear algebra's single entry charge after operands.
    eval.tick(span)?;
    eval.record(Event::VmOwnedSpectral);
    step(start_operator(args, eval, span)?, arguments, eval.backend)
}

impl Machine<'_> {
    #[inline(never)]
    pub(super) fn spectral_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: SpectralSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| {
                call.operation() == crate::hir::CoreOp::LinEigshApply && call.span() == span
            })
            .ok_or_else(|| invariant(span, "invalid verified matrix-free spectral call origin"))?;
        let ([_, _, callback, _], [_, _, value, _]) = (call.operands(), &*args) else {
            return Err(invariant(span, "verified spectral origin has no callback"));
        };
        if let Some(expected) = site.callback {
            let signature = &eval.p.node(*callback).ty;
            if self.native_callback(value, signature, span)? != expected {
                return Err(invariant(
                    span,
                    "verified spectral site has a foreign callback",
                ));
            }
        }
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Spectral(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified spectral return owner"))?;
        let next = prepare_spectral(eval, &args, None, span)?;
        self.advance_native(eval, destination, NativeFamily::Spectral, next, None, span)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{constructio::watch, with_registrum};
    use crate::{
        hir_eval::cancellation::during_poll_countdown, parser, semantic, CancellationToken,
        ExecutionBackend, FsInput, RuntimeOptions,
    };

    const SOURCE: &str = r#"
<< arr
<< lin
matrix := form [1n 1n] [2r]
matvec(v:array[r]):array[r] := arr.axes [1n] v
solve(n:n):.{ values:array[r], vectors:array[r], residuals:array[r], iterations:n }^linerr := lin.eigsh_apply n 1n &matvec .{ basis := 1n, max_restarts := 0n, tolerance := 1e-10r }
! =>
    ! print (solve 1n)
"#;

    #[test]
    fn spectral_scheduler_never_reenters_reference_and_owns_every_matvec() {
        let syntax = parser::parse(SOURCE).unwrap();
        let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |vm| {
                with_registrum(vm, || {
                    watch::during(|| {
                        let mut output = Vec::new();
                        let (exit, stats, work) = checked
                            .run_with_host_execution_metrics(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut output,
                                RuntimeOptions {
                                    optimize,
                                    ..RuntimeOptions::default()
                                },
                                true,
                            )
                            .unwrap();
                        assert_eq!(exit.status, 0);
                        assert!(output.starts_with(b"ok "), "{output:?}");
                        assert_eq!(stats.vm_owned_spectral_calls, usize::from(vm));
                        assert_eq!(stats.vm_spectral_publications, usize::from(vm));
                        assert_eq!(
                            stats.vm_spectral_callback_entries,
                            stats.vm_spectral_callback_returns
                        );
                        if vm {
                            assert!(stats.vm_spectral_callback_entries >= 2, "{stats:?}");
                        } else {
                            assert_eq!(stats.vm_spectral_callback_entries, 0);
                        }
                        (output, work.unwrap().work_units)
                    })
                })
            };
            assert_eq!(run(true), run(false));
        }
    }

    #[test]
    fn matrix_free_hamiltonian_owns_dense_startup_and_callback_bodies() {
        let source =
            include_str!("../../../../tests/fixtures/numerical/coupled-hamiltonian-operator.flx");
        let syntax = parser::parse(source).unwrap();
        let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let mut options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                options.resources.max_work = 2_000_000;
                let (exit, stats, charges) = backend
                    .during(|| {
                        checked.run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                            true,
                        )
                    })
                    .unwrap();
                assert_eq!(exit.status, 0);
                assert!(output.starts_with(b"[6]\n"));
                if backend == ExecutionBackend::Vm {
                    assert_eq!(stats.hir_dispatches, 0);
                    assert_eq!(stats.hir_fallback_dispatches, 0);
                    assert_eq!(stats.hir_root_action_entries, 0);
                    assert_eq!(stats.vm_owned_spectral_calls, 1);
                    assert_eq!(stats.vm_spectral_publications, 1);
                    assert!(stats.vm_spectral_callback_entries > 6);
                    assert_eq!(
                        stats.vm_spectral_callback_entries,
                        stats.vm_spectral_callback_returns
                    );
                }
                (output, charges.unwrap().work_units)
            };
            assert_eq!(run(ExecutionBackend::Vm), run(ExecutionBackend::Hir));
        }
    }

    #[test]
    fn opaque_callback_function_parameter_does_not_enroll_terminal() {
        let source = SOURCE
            .replace("solve(n:n)", "solve(n:n,f:array[r]->array[r])")
            .replace("n 1n &matvec", "n 1n f")
            .replace("(solve 1n)", "(solve 1n &matvec)");
        let syntax = parser::parse(&source).unwrap();
        let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        with_registrum(true, || {
            watch::during(|| {
                let mut output = Vec::new();
                let (exit, stats, _) = checked
                    .run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions::default(),
                        true,
                    )
                    .unwrap();
                assert_eq!(exit.status, 0);
                assert!(output.starts_with(b"ok "), "{output:?}");
                assert_eq!(stats.vm_owned_spectral_calls, 0);
                assert_eq!(stats.vm_spectral_callback_entries, 0);
            })
        });
    }

    #[test]
    fn matrix_free_native_demand_preserves_work_cancellation_and_callback_fault() {
        let stored = SOURCE
            .replace(
                "lin.eigsh_apply n 1n &matvec .{",
                "@@ &lin.eigsh_apply (n, 1n, &matvec, .{",
            )
            .replace("1e-10r }\n", "1e-10r })\n");
        check_matrix_free_cutoffs(SOURCE, ExecutionBackend::Preview);
        check_matrix_free_cutoffs(&stored, ExecutionBackend::Vm);
    }

    fn check_matrix_free_cutoffs(source: &str, candidate: ExecutionBackend) {
        for source in [
            source.to_owned(),
            source.replace("arr.axes [1n] v", "matrix"),
            source.replace("arr.axes [1n] v", "? (= (// 1n 0n) 0n) v v"),
        ] {
            let syntax = parser::parse(&source).unwrap();
            let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
            for optimize in [false, true] {
                let options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                let run = |backend: ExecutionBackend, work, poll| {
                    backend.during(|| {
                        watch::during(|| {
                            let mut output = Vec::new();
                            let mut options = options;
                            options.resources.max_work = work;
                            let token = CancellationToken::new();
                            let mut execute = || {
                                checked
                                    .run_with_host_cancellation(
                                        &mut FsInput,
                                        &mut std::io::empty(),
                                        &[],
                                        &mut output,
                                        options,
                                        &token,
                                    )
                                    .map(|exit| exit.status)
                            };
                            let result = if let Some(cutoff) = poll {
                                during_poll_countdown(cutoff, execute)
                            } else {
                                execute()
                            };
                            (result, output)
                        })
                    })
                };
                let max = options.resources.max_work;
                let expected = run(ExecutionBackend::Hir, max, None);
                if source.contains("// 1n 0n") {
                    let error = expected.0.as_ref().unwrap_err();
                    assert!(error.message.contains("division by zero"), "{error:?}");
                    assert!(expected.1.is_empty());
                } else if source.contains(":= matrix") {
                    assert!(expected.1.starts_with(b"err badshape"), "{expected:?}");
                } else {
                    assert!(expected.1.starts_with(b"ok "), "{expected:?}");
                }
                assert_eq!(run(candidate, max, None), expected);
                let mut closed = false;
                for cutoff in 1..512 {
                    let reference = run(ExecutionBackend::Hir, cutoff, None);
                    assert_eq!(run(candidate, cutoff, None), reference, "work {cutoff}");
                    if reference == expected {
                        closed = true;
                        break;
                    }
                }
                assert!(closed);
                let mut closed = false;
                for cutoff in 0..512 {
                    let reference = run(ExecutionBackend::Hir, max, Some(cutoff));
                    assert_eq!(
                        run(candidate, max, Some(cutoff)),
                        reference,
                        "poll {cutoff}"
                    );
                    if reference == expected {
                        closed = true;
                        break;
                    }
                }
                assert!(closed);
            }
        }
    }

    #[test]
    fn spectral_scratch_releases_and_mid_demand_iteration_limit_is_fatal() {
        let syntax = parser::parse(SOURCE).unwrap();
        let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            with_registrum(true, || {
                watch::during(|| {
                    let run = |max_iterations| {
                        let mut options = RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        };
                        if let Some(limit) = max_iterations {
                            options.resources.max_numeric_iterations = limit;
                        }
                        let mut output = Vec::new();
                        let result = checked.run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                            true,
                        );
                        (result, output)
                    };
                    let (first, expected) = run(None);
                    let (exit, stats, memory) = first.unwrap();
                    let memory = memory.unwrap();
                    assert_eq!(exit.status, 0);
                    assert_eq!(stats.vm_owned_spectral_calls, 1);
                    assert!(stats.vm_spectral_callback_returns >= 2, "{stats:?}");
                    assert_eq!(stats.vm_spectral_publications, 1);
                    let mut profiled_output = Vec::new();
                    let (_, resources) = checked
                        .run_with_host_resource_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut profiled_output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                        )
                        .unwrap();
                    assert!(resources.tracked_peak_bytes > resources.tracked_live_bytes);
                    assert_eq!(profiled_output, expected);
                    let (failed, emitted) = run(Some(1));
                    let error = failed.unwrap_err();
                    assert!(error
                        .message
                        .contains("runtime numeric iteration limit exceeded"));
                    assert!(emitted.is_empty());
                    let (retry, emitted) = run(None);
                    let (exit, next, after) = retry.unwrap();
                    assert_eq!(exit.status, 0);
                    assert_eq!(
                        next.vm_spectral_callback_entries,
                        stats.vm_spectral_callback_entries
                    );
                    assert_eq!(
                        next.vm_spectral_callback_returns,
                        stats.vm_spectral_callback_returns
                    );
                    assert_eq!(next.vm_spectral_publications, 1);
                    assert_eq!(after.unwrap(), memory);
                    assert_eq!(emitted, expected);
                })
            });
        }
    }
}
