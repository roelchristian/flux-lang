//! Reuse only the immutable output of explicit-VM execution admission.
use super::{admit, invariant, ExecutionBackend, Images, R};
use crate::{
    hir::{ExecutionIr, LexicalSlots, Span},
    hir_eval::phase_detail,
};
use std::{cell::RefCell, rc::Rc};

struct VerifiedPlan {
    generation: Rc<LexicalSlots>,
    images: Images,
}

/// One entry per independently admitted HIR, not one per backend or run.
/// Keeping this on the program (not inside its lexical slots) avoids a
/// cycle: a verified startup may itself own the lexical generation.
#[derive(Default)]
pub(crate) struct VmPlanCache(RefCell<Option<Rc<VerifiedPlan>>>);

impl Clone for VmPlanCache {
    fn clone(&self) -> Self {
        // Public raw HIR clones can mutate their arenas before admission.
        Self::default()
    }
}

impl VmPlanCache {
    pub(crate) fn clear(&self) {
        drop(self.0.borrow_mut().take());
    }

    pub(crate) fn contains_generation(&self, generation: &Rc<LexicalSlots>) -> bool {
        self.for_generation(generation).is_some()
    }

    fn for_generation(&self, generation: &Rc<LexicalSlots>) -> Option<Rc<VerifiedPlan>> {
        self.0
            .borrow()
            .as_ref()
            .filter(|plan| Rc::ptr_eq(&plan.generation, generation))
            .cloned()
    }
}

pub(in crate::hir_eval::engine) struct PreparedVm<'a> {
    plan: Rc<VerifiedPlan>,
    // A newly lowered set of images may initially cover only part of the
    // program. Only the ingress owner can publish it after its ordinary
    // root/startup checks; errors and refusals are never memoized.
    publish: Option<&'a VmPlanCache>,
}

impl PreparedVm<'_> {
    pub(in crate::hir_eval::engine) fn images(&self) -> &Images {
        &self.plan.images
    }

    pub(in crate::hir_eval::engine) fn remember(&self) {
        if let Some(cache) = self.publish {
            *cache.0.borrow_mut() = Some(self.plan.clone());
        }
    }
}

pub(in crate::hir_eval::engine) fn explicit_plan(
    ir: ExecutionIr<'_>,
    span: Span,
) -> R<Option<PreparedVm<'_>>> {
    let program = ir.program();
    let generation = program
        .lexical_slots()
        .ok_or_else(|| invariant(span, "checked lexical slot plan is absent"))?;
    let cache = &program.vm_plan;
    let cached = cache.for_generation(&generation);
    phase_detail::cache(cached.is_some());
    if let Some(plan) = cached {
        return Ok(Some(PreparedVm {
            plan,
            publish: None,
        }));
    }
    Ok(
        admit(program, ExecutionBackend::Vm)?.map(|images| PreparedVm {
            plan: Rc::new(VerifiedPlan { generation, images }),
            publish: Some(cache),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir::{ExprId, HirProgram},
        hir_eval, parser, semantic, CancellationToken, Error, HostCapabilities, HostCapability,
        HostEnvironment, OpenedInput, RuntimeInput, RuntimeOptions,
    };
    use std::io;

    const CLOCK: &str =
        include_str!("../../../../tests/fixtures/effects/control/host-clock-now.flx");
    const HOST_THEN_CALLABLES: &str = r#"<< "clock"
via(anchor:~m[n], instrument:~m[n], x:n):n | applicative ~m := x
make(anchor:~m[n]):(n->n) | applicative ~m := \ x ->
    via anchor (@1 x) x
run(x:n):n := + (@ (make (?1 1n)) x) (@ (make [1n]) x)
stages(x:n):n->n->n := \y -> \n -> + (+ x y) n
folded(x:n):n := @@ &stages (x,4n,5n)
!^ =>
    ! print "before"
    now := ! clock.now
    ! print now
    + (run 5n) (folded 3n)
"#;
    const STARTUP: &str = "result := even base\nbase := 4n\neven(x:n):b := ? (= x 0) 1b (odd (- x 1))\nodd(x:n):b := ? (= x 0) 0b (even (- x 1))\n";

    fn cache(program: &HirProgram) -> Option<Rc<VerifiedPlan>> {
        program
            .vm_plan
            .for_generation(&program.lexical_slots().unwrap())
    }

    fn prepared<T>(source: &str, test: impl FnOnce(&HirProgram) -> T) -> T {
        let parsed = parser::parse(source).unwrap();
        let checked = semantic::prepare(&parsed, semantic::Mode::Script).unwrap();
        test(checked.hir())
    }

    struct Clock<F>(F);

    impl<F: FnMut() -> i128> RuntimeInput for Clock<F> {
        fn open(&mut self, _: &str) -> io::Result<OpenedInput> {
            panic!("fixture must not open input");
        }

        fn wall_clock_ns(&mut self) -> io::Result<i128> {
            Ok(self.0())
        }
    }

    fn run(
        ir: ExecutionIr<'_>,
        backend: ExecutionBackend,
        options: RuntimeOptions,
        capabilities: HostCapabilities,
        token: Option<&CancellationToken>,
        tick: impl FnMut() -> i128,
    ) -> (Result<u8, Error>, Vec<u8>) {
        let mut stdout = Vec::new();
        let result = backend.during(|| {
            hir_eval::run_admitted_in_host(
                ir,
                HostEnvironment {
                    files: &mut Clock(tick),
                    stdin: &mut io::empty(),
                    arguments: &[],
                    stdout: &mut stdout,
                    capabilities,
                },
                options,
                token,
            )
        });
        (result.map(|out| out.status), stdout)
    }

    fn startup(ir: ExecutionIr<'_>, backend: ExecutionBackend) {
        assert_eq!(
            run(
                ir,
                backend,
                RuntimeOptions::default(),
                HostCapabilities::NONE,
                None,
                || panic!("no host observations at startup"),
            ),
            (Ok(0), vec![])
        );
    }

    #[test]
    fn vm_plan_cache_is_cold_until_owned_ingress_and_ignores_other_backends() {
        prepared(STARTUP, |program| {
            let ir = ExecutionIr::from_prepared(program);
            assert!(cache(program).is_none());
            let Ok(Some(trial)) = explicit_plan(ir, Span::default()) else {
                panic!("expected a verified VM plan");
            };
            assert!(trial.publish.is_some(), "cold executable lowering");
            assert!(matches!(trial.images().startup(ir), Ok(Some(_))));
            // Building alone must not publish a candidate before ingress.
            assert!(cache(program).is_none());
            for backend in [ExecutionBackend::Hir, ExecutionBackend::Preview] {
                startup(ir, backend);
                assert!(cache(program).is_none(), "{backend:?} must not publish");
            }
            startup(ir, ExecutionBackend::Vm);
            let saved = cache(program).unwrap();
            assert!(!Rc::ptr_eq(&saved, &trial.plan));
            let Ok(Some(reused)) = explicit_plan(ir, Span::default()) else {
                panic!("expected a verified VM plan");
            };
            assert!(reused.publish.is_none(), "existing admission is a hit");
            assert!(Rc::ptr_eq(&saved, &reused.plan));
            for backend in [ExecutionBackend::Hir, ExecutionBackend::Preview] {
                startup(ir, backend);
                assert!(Rc::ptr_eq(&saved, &cache(program).unwrap()));
            }
            for optimize in [false, true] {
                let (out, events, _) = ExecutionBackend::Vm
                    .during(|| {
                        hir_eval::run_execution_measured_prevalidated(
                            program,
                            &mut crate::FsInput,
                            &mut io::empty(),
                            &[],
                            &mut Vec::new(),
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            false,
                        )
                    })
                    .unwrap();
                assert_eq!(out.status, 0);
                assert_eq!(events.vm_startup_initializer_publications, 2);
                assert_eq!(events.hir_dispatches, 0);
                assert!(Rc::ptr_eq(&saved, &cache(program).unwrap()));
            }
        });
    }

    #[test]
    fn phase_detail_vm_cache_observes_cold_hit_and_readmission_without_repeating_host_effects() {
        prepared(CLOCK, |program| {
            let mut calls = 0;
            let run = |ir, grant, token, calls: &mut usize| {
                let mut stdout = Vec::new();
                let result = ExecutionBackend::Vm.during(|| {
                    hir_eval::run_admitted_in_host_phase_detail(
                        ir,
                        HostEnvironment {
                            files: &mut Clock(|| {
                                *calls += 1;
                                17
                            }),
                            stdin: &mut io::empty(),
                            arguments: &[],
                            stdout: &mut stdout,
                            capabilities: grant,
                        },
                        RuntimeOptions::default(),
                        token,
                    )
                });
                (result, stdout)
            };
            let console = HostCapabilities::NONE.with(HostCapability::ConsoleOutput);
            let allow = console.with(HostCapability::Clock);
            let ir = ExecutionIr::from_prepared(program);
            let (result, out) = run(ir, allow, None, &mut calls);
            let (_, cold) = result.unwrap();
            let cold = cold.detail.unwrap();
            assert_eq!(out, b"before\nok 17\n");
            assert_eq!(calls, 1);
            assert_eq!(cold.executable_cache_misses, 1);
            assert_eq!(cold.executable_cache_hits, 0);
            assert!(cold.executable_lowering_attempts > 0);
            assert!(cold.executable_verification_attempts > 0);
            assert_eq!(cold.retained_executable_plans, 1);

            let (result, out) = run(ir, console, None, &mut calls);
            let (_, warm) = result.unwrap();
            let warm = warm.detail.unwrap();
            assert_eq!(out, b"before\nerr denied clock.now\n");
            assert_eq!(calls, 1, "warm graph must get the current grants");
            assert_eq!(warm.executable_cache_misses, 0);
            assert_eq!(warm.executable_cache_hits, 1);
            assert_eq!(warm.executable_lowering_attempts, 0);
            assert_eq!(warm.executable_verification_attempts, 0);
            assert_eq!(warm.retained_executable_plans, 1);
            assert!(warm.executable_lowering.is_zero());
            assert!(warm.executable_verification.is_zero());

            let token = CancellationToken::new();
            token.cancel();
            let (result, out) = run(ir, allow, Some(&token), &mut calls);
            assert_eq!(result.unwrap_err().message, "R0001: execution cancelled");
            assert!(out.is_empty());
            assert_eq!(calls, 1);

            let ir = ExecutionIr::admit(program).unwrap();
            let (result, out) = run(ir, allow, None, &mut calls);
            let (_, readmitted) = result.unwrap();
            let readmitted = readmitted.detail.unwrap();
            assert_eq!(out, b"before\nok 17\n");
            assert_eq!(calls, 2);
            assert_eq!(readmitted.executable_cache_misses, 1);
            assert!(readmitted.executable_lowering_attempts > 0);
            assert_eq!(readmitted.retained_executable_plans, 1);
        });
    }

    #[test]
    fn phase_detail_nested_host_execution_keeps_outer_and_inner_cache_attribution_separate() {
        const NESTED: &str = "initial := 2n\n!^ =>\n    ! print initial\n";
        prepared(CLOCK, |outer| {
            prepared(NESTED, |nested| {
                let outer = ExecutionIr::from_prepared(outer);
                let nested = ExecutionIr::from_prepared(nested);
                let console = HostCapabilities::NONE.with(HostCapability::ConsoleOutput);
                let mut clock_calls = 0;
                let mut stdout = Vec::new();
                let mut seen = Vec::new();
                let (out, report) = ExecutionBackend::Vm
                    .during(|| {
                        hir_eval::run_admitted_in_host_phase_detail(
                            outer,
                            HostEnvironment {
                                files: &mut Clock(|| {
                                    clock_calls += 1;
                                    for expected_miss in [1, 0] {
                                        let mut nested_stdout = Vec::new();
                                        let (out, report) =
                                            hir_eval::run_admitted_in_host_phase_detail(
                                                nested,
                                                HostEnvironment {
                                                    files: &mut crate::FsInput,
                                                    stdin: &mut io::empty(),
                                                    arguments: &[],
                                                    stdout: &mut nested_stdout,
                                                    capabilities: console,
                                                },
                                                RuntimeOptions::default(),
                                                None,
                                            )
                                            .unwrap();
                                        assert_eq!(out.status, 0);
                                        assert_eq!(nested_stdout, b"2\n");
                                        let inner = report.detail.unwrap();
                                        assert_eq!(inner.executable_cache_misses, expected_miss);
                                        assert_eq!(inner.executable_cache_hits, 1 - expected_miss);
                                        assert_eq!(
                                            inner.executable_lowering_attempts > 0,
                                            expected_miss == 1
                                        );
                                        seen.push(inner);
                                    }
                                    23
                                }),
                                stdin: &mut io::empty(),
                                arguments: &[],
                                stdout: &mut stdout,
                                capabilities: console.with(HostCapability::Clock),
                            },
                            RuntimeOptions::default(),
                            None,
                        )
                    })
                    .unwrap();
                assert_eq!(clock_calls, 1);
                assert_eq!(out.status, 0);
                assert_eq!(stdout, b"before\nok 23\n");
                assert_eq!(seen.len(), 2);
                let outer = report.detail.unwrap();
                assert_eq!(outer.executable_cache_misses, 1);
                assert_eq!(outer.executable_cache_hits, 0);
                assert!(outer.executable_verification_attempts > 0);
                // Nested wall time may belong to an external host wait in
                // the outer run; nested render buckets must remain separate.
                assert!(outer.root_host_io >= seen[0].root_host_io + seen[1].root_host_io);
            });
        });
    }

    #[test]
    fn vm_plan_cache_discards_stale_plans_on_clone_and_failed_raw_admission() {
        prepared(STARTUP, |program| {
            startup(ExecutionIr::from_prepared(program), ExecutionBackend::Vm);
            let original = cache(program).unwrap();
            let mut raw = program.clone();
            assert!(raw.vm_plan.0.borrow().is_none(), "clone starts cold");
            startup(ExecutionIr::admit(&raw).unwrap(), ExecutionBackend::Vm);
            let old = cache(&raw).unwrap();
            assert!(!Rc::ptr_eq(&old, &original));
            assert!(!Rc::ptr_eq(&old.generation, &original.generation));

            let entry = raw.entry;
            raw.entry = Some(ExprId(usize::MAX));
            let mut stdout = Vec::new();
            let bad = ExecutionBackend::Vm.during(|| {
                hir_eval::run_in_host(
                    &raw,
                    HostEnvironment {
                        files: &mut crate::FsInput,
                        stdin: &mut io::empty(),
                        arguments: &[],
                        stdout: &mut stdout,
                        capabilities: HostCapabilities::NONE,
                    },
                    RuntimeOptions::default(),
                )
            });
            assert!(bad.is_err());
            assert!(stdout.is_empty());
            assert!(raw.lexical_slots().is_none());
            assert!(
                raw.vm_plan.0.borrow().is_none(),
                "failure invalidates cache"
            );
            raw.entry = entry;

            let fresh = ExecutionIr::admit(&raw).unwrap();
            assert!(
                old.images.startup(fresh).is_err(),
                "foreign lexical generation"
            );
            assert!(cache(&raw).is_none());
            startup(fresh, ExecutionBackend::Vm);
            let new = cache(&raw).unwrap();
            assert!(!Rc::ptr_eq(&old, &new));
            assert!(!Rc::ptr_eq(&old.generation, &new.generation));
            assert!(Rc::ptr_eq(&original, &cache(program).unwrap()));
        });
    }

    #[test]
    fn vm_plan_cache_reapplies_authority_cancellation_and_run_limits() {
        prepared(CLOCK, |program| {
            let ir = ExecutionIr::from_prepared(program);
            let console = HostCapabilities::NONE.with(HostCapability::ConsoleOutput);
            let allow = console.with(HostCapability::Clock);
            let initial = run(
                ir,
                ExecutionBackend::Vm,
                RuntimeOptions::default(),
                allow,
                None,
                || -10_001,
            );
            assert_eq!(initial, (Ok(0), b"before\nok -10001\n".to_vec()));
            let saved = cache(program).unwrap();
            let generic = RuntimeOptions {
                optimize: false,
                ..RuntimeOptions::default()
            };
            assert_eq!(
                run(ir, ExecutionBackend::Vm, generic, allow, None, || -27),
                (Ok(0), b"before\nok -27\n".to_vec())
            );
            assert_eq!(
                run(ir, ExecutionBackend::Vm, generic, console, None, || {
                    panic!("stale clock authority")
                }),
                (Ok(0), b"before\nerr denied clock.now\n".to_vec())
            );
            let token = CancellationToken::new();
            token.cancel();
            let (cancelled, out) = run(
                ir,
                ExecutionBackend::Vm,
                generic,
                allow,
                Some(&token),
                || panic!("pre-cancelled execution must not reach the clock"),
            );
            assert_eq!(cancelled.unwrap_err().message, "R0001: execution cancelled");
            assert!(out.is_empty());
            let mut small = generic;
            small.resources.max_exact_bits = 8;
            let (limited, out) = run(ir, ExecutionBackend::Vm, small, allow, None, || -10_001);
            assert!(limited
                .unwrap_err()
                .message
                .contains("exact numeric resource bit limit"));
            assert_eq!(out, b"before\n");
            assert!(Rc::ptr_eq(&saved, &cache(program).unwrap()));
        });
    }

    #[test]
    fn vm_plan_cache_pins_callable_identity_after_nested_same_graph_readmission() {
        use crate::{core::operation::CoreOp, hir::executable::Callee};
        prepared(HOST_THEN_CALLABLES, |program| {
            let ir = ExecutionIr::from_prepared(program);
            let body = program.groups.iter().flatten().next().unwrap().body;
            let allow = HostCapabilities::NONE
                .with(HostCapability::ConsoleOutput)
                .with(HostCapability::Clock);
            for optimize in [false, true] {
                let options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                let mut clock_calls = 0;
                let (outer, out) = run(ir, ExecutionBackend::Vm, options, allow, None, || {
                    clock_calls += 1;
                    assert_eq!(ExecutionBackend::selected(), ExecutionBackend::Vm);
                    let active = cache(program).unwrap();
                    // This is the actual root image, not a spare scalar
                    // island whose guarded sites might never execute.
                    let owner = active.images.ingress.closed.unwrap().target;
                    let image = active.images.scalar[owner.region.slot()].as_ref().unwrap();
                    let callees = || image.code.sites.iter().map(|site| site.callee);
                    assert!(callees().any(|callee| matches!(
                        callee,
                        Callee::WitnessedContext(site) if site.operation == CoreOp::ContextPure
                    )));
                    assert!(
                        callees().any(|callee| matches!(callee, Callee::CapturedIndirect { .. }))
                    );
                    assert!(callees().any(|callee| matches!(callee, Callee::StagedTuple(_))));

                    let before = program.callable_descriptor(body).unwrap();
                    let nested = ExecutionIr::admit(program).unwrap();
                    let after = program.callable_descriptor(body).unwrap();
                    assert!(
                        !Rc::ptr_eq(&before, &after),
                        "re-admission replaces the table"
                    );
                    assert!(cache(program).is_none());
                    assert_eq!(
                        run(nested, ExecutionBackend::Hir, options, allow, None, || -7),
                        (Ok(22), b"before\nok -7\n".to_vec())
                    );
                    assert!(cache(program).is_none());
                    assert_eq!(ExecutionBackend::selected(), ExecutionBackend::Vm);
                    assert_eq!(
                        run(nested, ExecutionBackend::Vm, options, allow, None, || -11),
                        (Ok(22), b"before\nok -11\n".to_vec())
                    );
                    assert!(!Rc::ptr_eq(&active, &cache(program).unwrap()));
                    -13
                });
                assert_eq!(
                    outer,
                    Ok(22),
                    "post-host callable guards use the active epoch"
                );
                assert_eq!(out, b"before\nok -13\n");
                assert_eq!(clock_calls, 1);
                assert!(cache(program).is_some());
            }
        });
    }
}
