use super::super::{constructio::watch, with_registrum};
use crate::{parser::parse, semantic, FsInput, ResourcePolicy, RuntimeOptions};

const SOURCE: &str = include_str!("../../../../../tests/fixtures/streams/seeded/vm-staged.flx");

#[test]
fn seeded_callbacks_and_operands_are_owned_by_one_verified_vm() {
    let parsed = parse(SOURCE).unwrap();
    let prepared = semantic::prepare(&parsed, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm, resources| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut output = Vec::new();
                    let result = prepared.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            resources,
                        },
                        true,
                    );
                    (result, output)
                })
            })
        };
        let resource = ResourcePolicy::default();
        let (reference, expected) = run(false, resource);
        let (_, _, reference_metrics) = reference.unwrap();
        let work = reference_metrics.unwrap().work_units;
        let (candidate, output) = run(true, resource);
        let (_, counters, numerical) = candidate.unwrap();
        assert_eq!(output, b"before\n[7 71 713 7132]\n7132\nafter\n");
        assert_eq!(output, expected);
        assert_eq!(numerical.unwrap().work_units, work);
        assert_eq!(counters.vm_seeded_sites, 2);
        assert_eq!(counters.vm_image_entries, 2);
        assert_eq!(counters.vm_seeded_prefix_entries, 6);
        assert_eq!(counters.vm_seeded_prefix_returns, 6);
        assert_eq!(counters.vm_seeded_element_entries, 6);
        assert_eq!(counters.vm_seeded_element_returns, 6);
        assert_eq!(counters.vm_seeded_fold_publications, 1);
        assert_eq!(counters.vm_seeded_scan_publications, 1);
        assert_eq!(counters.vm_fold_callback_vm_returns, 0);
        for limit in 1..work {
            let limited = ResourcePolicy {
                max_work: limit,
                ..resource
            };
            let (candidate, output) = run(true, limited);
            let (reference, expected) = run(false, limited);
            assert_eq!(output, expected, "work={limit}");
            assert_eq!(
                candidate.unwrap_err(),
                reference.unwrap_err(),
                "work={limit}"
            );
        }
    }
}

#[test]
fn strict_seeded_execution_keeps_first_fault_and_every_controlled_poll() {
    use crate::hir_eval::cancellation::during_poll_countdown;
    let options = |optimize| RuntimeOptions {
        optimize,
        resources: ResourcePolicy::default(),
    };
    let run = |source: &str| {
        let syntax = parse(source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let execute = |vm, options, cutoff: Option<usize>| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut output = Vec::new();
                    let token = crate::CancellationToken::new();
                    let mut run = || {
                        prepared
                            .run_with_host_cancellation(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut output,
                                options,
                                &token,
                            )
                            .map(|output| output.status)
                    };
                    let result = match cutoff {
                        Some(cut) => during_poll_countdown(cut, run),
                        None => run(),
                    };
                    (result, output)
                })
            })
        };
        for optimize in [false, true] {
            let option = options(optimize);
            let expected = execute(false, option, None);
            assert_eq!(execute(true, option, None), expected);
            if expected.0.is_ok() {
                let mut reached_success = false;
                for cutoff in 0..512 {
                    let reference = execute(false, option, Some(cutoff));
                    assert_eq!(
                        execute(true, option, Some(cutoff)),
                        reference,
                        "poll {cutoff}"
                    );
                    if reference == expected {
                        reached_success = true;
                        break;
                    }
                    assert!(expected.1.starts_with(&reference.1));
                    assert!(reference
                        .0
                        .unwrap_err()
                        .message
                        .contains("execution cancelled"));
                }
                assert!(reached_success);
            } else {
                assert_eq!(expected.1, b"before\n");
                assert!(expected.0.unwrap_err().message.contains("division by zero"));
            }
        }
    };
    run(SOURCE);
    // Force all these failures through the enclosed VM reduction, not a
    // legacy root operand or native recursive bridge.
    for (call, tail) in [
        ("run_scan 0z 0z 0z", None),
        ("run_scan 1z 0z 0z", None),
        ("run_scan 1z 1z 0z", None),
        ("run_scan 1z 1z 1z", Some("2z 3z")),
        ("run_scan 1z 1z 1z", Some("3z 0z")),
    ] {
        let mut broken = SOURCE.replace("run_scan 1z 1z 1z", call);
        if let Some(tail) = tail {
            broken = broken.replace("[(// 1z gate) 3z 2z]", &format!("[(// 1z gate) {tail}]"));
        }
        run(&broken);
        run(&broken.replace("(run_scan ", "(run_fold "));
    }
}

#[test]
fn known_binary_reducer_can_bind_prefix_without_opening_an_activation() {
    let syntax = parse(
        r#"
plus(a:z,b:z):z := + a b
scan(n:z):[z] := \: plus n [1z 3z]
fold(n:z):z := /: plus n [1z 3z]
!^ =>
    ! print (scan 7z, fold 7z)
"#,
    )
    .unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    with_registrum(true, || {
        watch::during(|| {
            let mut output = Vec::new();
            let (_, stats, _) = prepared
                .run_with_host_execution_metrics(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut output,
                    RuntimeOptions::default(),
                    false,
                )
                .unwrap();
            assert_eq!(output, b"([7 8 11], 11)\n");
            assert_eq!(stats.vm_seeded_prefix_entries, 0);
            assert_eq!(stats.vm_seeded_prefix_returns, 4);
            assert_eq!(stats.vm_seeded_element_entries, 4);
            assert_eq!(stats.vm_seeded_element_returns, 4);
            assert_eq!(stats.vm_image_entries, 2);
        })
    });
}

#[test]
fn seeded_shape_return_settles_before_element_acceptance() {
    const SHAPED: &str = include_str!("../../../../../tests/fixtures/streams/seeded/shaped.flx");
    let cases = [
        (SHAPED.to_owned(), None),
        (
            SHAPED.replace("run_fold [|1z 2z] [|3z 4z]", "run_fold [|1z 2z] [|3z]"),
            Some("argument"),
        ),
        (
            include_str!("../../../../../tests/fixtures/streams/seeded/shape-return-fault.flx")
                .to_owned(),
            Some("result"),
        ),
    ];
    for (source, fault) in cases {
        let syntax = parse(&source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let execute = |vm| {
                with_registrum(vm, || {
                    watch::during(|| {
                        let mut output = Vec::new();
                        let result = prepared.run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                resources: ResourcePolicy::default(),
                            },
                            true,
                        );
                        (result, output)
                    })
                })
            };
            let ((reference, expected), reference_attempts) =
                super::super::mensura::observing_shape_attempts(|| execute(false));
            assert_eq!(reference_attempts, [None, None]);
            let ((candidate, output), candidate_attempts) =
                super::super::mensura::observing_shape_attempts(|| execute(true));
            let op = if fault.is_none() {
                "\\: keep a [x]"
            } else {
                "/: keep a [x]"
            };
            let attempt = source.find(op).expect("authored seeded callback span");
            assert_eq!(candidate_attempts[0], Some(attempt));
            assert_eq!(
                candidate_attempts[1],
                (fault != Some("argument")).then_some(attempt)
            );
            assert_eq!(output, expected);
            if let Some(fault) = fault {
                let expected = reference.unwrap_err();
                assert!(
                    expected.message.contains("dimension mismatch")
                        && expected.message.contains(fault),
                    "{fault}: {expected}"
                );
                assert_eq!(candidate.unwrap_err(), expected);
                assert_eq!(output, b"before\n");
            } else {
                let (_, _, reference) = reference.unwrap();
                let (_, metrics, candidate) = candidate.unwrap();
                assert_eq!(candidate.unwrap().work_units, reference.unwrap().work_units);
                assert_eq!(metrics.vm_seeded_element_returns, 2);
                assert_eq!(metrics.vm_shape_calls, 2);
                assert_eq!(metrics.vm_shape_returns, 2);
                assert_eq!(metrics.vm_seeded_fold_publications, 1);
                assert_eq!(metrics.vm_seeded_scan_publications, 1);
            }
        }
    }
}

#[test]
fn seeded_open_evidence_and_transitive_deferred_demand_decline_before_ownership() {
    const OPEN: &str =
        include_str!("../../../../../tests/fixtures/streams/seeded/open-contract.flx");
    const DEMAND: &str =
        include_str!("../../../../../tests/fixtures/streams/seeded/deferred-demand.flx");
    for (source, expected) in [(OPEN, "?1 7\n[?1 7 ?1 7 ?1 7]\n"), (DEMAND, "12\n")] {
        let syntax = parse(source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let execute = |vm| {
                with_registrum(vm, || {
                    let mut output = Vec::new();
                    let (_, stats, work) = prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                resources: ResourcePolicy::default(),
                            },
                            true,
                        )
                        .unwrap();
                    assert_eq!(stats.vm_seeded_sites, 0);
                    assert_eq!(stats.vm_seeded_fold_publications, 0);
                    assert_eq!(stats.vm_seeded_scan_publications, 0);
                    if vm && source == DEMAND {
                        // Standalone native stream materialisation retains
                        // its existing mixed backend route.
                        assert!(stats.nucleus_stream_calls > 0);
                    }
                    (output, work.unwrap().work_units)
                })
            };
            let reference = execute(false);
            assert_eq!(reference.0, expected.as_bytes());
            assert_eq!(execute(true), reference);
        }
    }
}

#[test]
fn nested_seeded_callbacks_share_ordered_return_custody() {
    const NESTED: &str =
        include_str!("../../../../../tests/fixtures/streams/seeded/nested-seeded.flx");
    let syntax = parse(NESTED).unwrap();
    let planned = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let execute = |vm| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut output = Vec::new();
                    let (_, metrics, work) = planned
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
                    if vm {
                        assert_eq!(metrics.vm_seeded_sites, 14);
                        assert_eq!(metrics.vm_seeded_fold_publications, 13);
                        assert_eq!(metrics.vm_seeded_scan_publications, 1);
                    }
                    (output, work.unwrap().work_units)
                })
            })
        };
        let reference = execute(false);
        assert_eq!(reference.0, b"[7 11 17 22]\n22\n");
        assert_eq!(execute(true), reference);
    }
}

const DYNAMIC: &str = include_str!("../../../../../tests/fixtures/traversal/dynamic-seeded.flx");

#[test]
fn explicit_vm_owns_both_dynamic_seeded_paths_without_preview_changes() {
    use crate::ExecutionBackend::{Default, Hir, Preview, Vm};

    let syntax = parse(DYNAMIC).unwrap();
    let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: crate::ExecutionBackend, resources| {
            backend.during(|| {
                let execute = || {
                    let mut output = Vec::new();
                    let result = checked.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            resources,
                        },
                        true,
                    );
                    (result, output)
                };
                if backend == Vm {
                    watch::during(execute)
                } else {
                    // Preview is deliberately mixed. Its existing HIR callback
                    // bridge must not be treated as new VM ownership.
                    execute()
                }
            })
        };
        let resources = ResourcePolicy::default();
        let (reference, stdout) = run(Hir, resources);
        let (reference, _, work) = reference.unwrap();
        let work = work.unwrap().work_units;
        assert_eq!(
            stdout,
            b"fold before\n7\nscan before\n[1 -2 -4 -5]\n1\n[1]\nafter\n"
        );
        for backend in [Default, Preview, Vm] {
            let (candidate, output) = run(backend, resources);
            let (candidate, counts, numerical) = candidate
                .unwrap_or_else(|error| panic!("{backend:?}, optimize={optimize}: {error:?}"));
            assert_eq!(output, stdout);
            assert_eq!(candidate.status, reference.status);
            assert_eq!(numerical.unwrap().work_units, work);
            if backend == Vm {
                assert_eq!(counts.hir_dispatches, 0);
                assert_eq!(counts.hir_root_action_entries, 0);
                assert_eq!(counts.hir_fallback_dispatches, 0);
                assert_eq!(counts.vm_seeded_sites, 4);
                assert_eq!(counts.vm_seeded_prefix_entries, 6);
                assert_eq!(counts.vm_seeded_prefix_returns, 6);
                assert_eq!(counts.vm_seeded_element_entries, 6);
                assert_eq!(counts.vm_seeded_element_returns, 6);
                assert_eq!(counts.vm_seeded_fold_publications, 2);
                assert_eq!(counts.vm_seeded_scan_publications, 2);
            } else {
                assert_eq!(counts.vm_seeded_sites, 0);
                assert_eq!(counts.hir_root_action_entries, 1, "{backend:?}");
                if backend == Default {
                    assert_eq!(counts.scalar_vm_instructions, 0);
                }
            }
        }
        for max_work in 1..work {
            let resources = ResourcePolicy {
                max_work,
                ..resources
            };
            let (actual, output) = run(Vm, resources);
            let (expected, stdout) = run(Hir, resources);
            assert_eq!(output, stdout, "work limit {max_work}");
            assert_eq!(
                actual.unwrap_err(),
                expected.unwrap_err(),
                "work limit {max_work}"
            );
        }
    }
}

#[test]
fn dynamic_seeded_keeps_distinct_curried_faults_and_authored_cancellation() {
    use crate::{hir_eval::cancellation::during_poll_countdown, ExecutionBackend};

    for (source, fault) in [
        (DYNAMIC.to_owned(), None),
        (
            DYNAMIC.replace("fold 1b [3z 2z 1z]", "fold 1b [8z 0z 1z]"),
            Some("// denominator denominator"),
        ),
        (
            DYNAMIC.replace("fold 1b [3z 2z 1z]", "fold 0b [1z 0z 2z]"),
            Some("(// (* item item) item)"),
        ),
    ] {
        let syntax = parse(&source).unwrap();
        let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let execute = |backend: ExecutionBackend, cutoff: Option<usize>| {
                backend.during(|| {
                    watch::during(|| {
                        let mut output = Vec::new();
                        let options = RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        };
                        let result = match cutoff {
                            Some(cutoff) => {
                                let token = crate::CancellationToken::new();
                                during_poll_countdown(cutoff, || {
                                    checked.run_with_host_cancellation(
                                        &mut FsInput,
                                        &mut std::io::empty(),
                                        &[],
                                        &mut output,
                                        options,
                                        &token,
                                    )
                                })
                            }
                            // Installing a cancellation token suppresses
                            // optimization. Exercise the uncancelled fault
                            // path with the actual requested policy.
                            None => checked.run_with_host_options(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut output,
                                options,
                            ),
                        };
                        (result.map(|result| result.status), output)
                    })
                })
            };
            let expected = execute(ExecutionBackend::Hir, None);
            assert_eq!(execute(ExecutionBackend::Vm, None), expected);
            if let Some(at) = fault {
                assert_eq!(expected.1, b"fold before\n");
                let err = expected.0.unwrap_err();
                assert!(err.message.contains("division by zero"));
                let start = source.find(at).unwrap();
                let span = err.structured().unwrap().primary;
                assert_eq!(
                    (err.start, span.start, span.end),
                    (start, start, start + at.len())
                );
            } else {
                assert!(expected.0.is_ok());
                assert!((0..1_024).any(|cutoff| {
                    let expected_at = execute(ExecutionBackend::Hir, Some(cutoff));
                    assert_eq!(
                        execute(ExecutionBackend::Vm, Some(cutoff)),
                        expected_at,
                        "cancellation poll {cutoff}"
                    );
                    if expected_at == expected {
                        true
                    } else {
                        assert!(expected_at
                            .0
                            .unwrap_err()
                            .message
                            .contains("execution cancelled"));
                        assert!(expected.1.starts_with(&expected_at.1));
                        false
                    }
                }));
            }
        }
    }
}
