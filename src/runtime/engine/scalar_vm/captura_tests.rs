use super::{constructio::watch, with_registrum};
use crate::{parser::parse, semantic, FsInput, RuntimeOptions};

const SCRIPT: &str = r#"pack(x:z): (z -> z, z -> z) := =>
    local(y:z):z := + x y
    (&local, \y -> - x y)
!^ =>
    a := pack 10z
    b := pack 30z
    ! print (@ (.1 a) 2z, @ (.2 b) 3z, @ (.1 b) 4z, @ (.2 a) 1z)
"#;

#[test]
fn vm_captures_construct_and_reify_distinct_environments_without_reentry() {
    let syntax = parse(SCRIPT).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut out = Vec::new();
                    let (_, metrics, numerical) = prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut out,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                        .unwrap();
                    (out, metrics, numerical.unwrap().work_units)
                })
            })
        };
        let (expected, reference, work) = run(false);
        let (out, candidate, candidate_work) = run(true);
        assert_eq!(expected, b"(12, 27, 34, 9)\n");
        assert_eq!(out, expected);
        assert_eq!(candidate_work, work);
        assert_eq!(reference.vm_closure_constructions, 0);
        assert_eq!(reference.vm_named_reifications, 0);
        assert_eq!(candidate.vm_closure_constructions, 2);
        assert_eq!(candidate.vm_named_reifications, 2);
        assert_eq!(candidate.vm_tuple_constructions, 2);
        assert_eq!(candidate.hir_root_action_entries, 1);
    }
}

#[test]
fn vm_partial_and_indirect_calls_use_checked_callee_and_keep_escaping_returns() {
    let source = r#"combine(a:z, b:z, c:z):z := + a (* b c)
make(a:z): z -> z := =>
    f := \x -> + a x
    f
factory(a:z): (z -> z, z) := =>
    f := make a
    p := @ (@ &combine a) 2z
    (f, @ p 6z)
!^ =>
    pair_a := factory 10z
    pair_b := factory 30z
    ! print (@ (.1 pair_a) 2z, .2 pair_a, @ (.1 pair_b) 5z, .2 pair_b)
"#;
    let syntax = parse(source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut out = Vec::new();
                    let (_, metrics, numerical) = prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut out,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                        .unwrap();
                    (out, metrics, numerical.unwrap().work_units)
                })
            })
        };
        let (expected, _, work) = run(false);
        let (out, candidate, candidate_work) = run(true);
        assert_eq!(expected, b"(12, 22, 35, 42)\n");
        assert_eq!(out, expected);
        assert_eq!(candidate_work, work);
        assert_eq!(candidate.vm_closure_constructions, 2);
        assert_eq!(candidate.vm_named_reifications, 2);
        assert_eq!(candidate.vm_partial_calls, 4);
        assert_eq!(candidate.vm_indirect_calls, 6);
        assert_eq!(candidate.vm_direct_calls, 2);
    }
}

#[test]
fn vm_owned_context_injection_uses_each_escaping_witness_and_declines_actions() {
    let source = include_str!("../../../../tests/fixtures/captura-ii/injected.flx");
    let syntax = parse(source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut out = Vec::new();
                    let (_, metrics, numerical) = prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut out,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                        .unwrap();
                    (out, metrics, numerical.unwrap().work_units)
                })
            })
        };
        let (expected, reference, work) = run(false);
        let (out, candidate, candidate_work) = run(true);
        assert_eq!(
            expected,
            b"(?1 12, [25], ok 37)\n(ok 31, ?1 13, [27], 44)\n"
        );
        assert_eq!(out, expected);
        assert_eq!(candidate_work, work);
        assert_eq!(reference.vm_contextual_injections, 0);
        assert_eq!(candidate.vm_closure_constructions, 4);
        assert_eq!(candidate.vm_contextual_injections, 6);
        assert!(candidate.vm_evidence_declines > 0);
        assert_eq!(candidate.vm_owned_capture_reads, 0);
    }
}

#[test]
fn whole_return_resumes_nested_block_suffix_without_reusing_a_retired_env() {
    let source = include_str!("../../../../tests/fixtures/captura-ii/nested-opaque.flx");
    let syntax = parse(source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut out = Vec::new();
                    let (_, metrics, numerical) = prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut out,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                        .unwrap();
                    (out, metrics, numerical.unwrap().work_units)
                })
            })
        };
        let (expected, _, work) = run(false);
        let (out, candidate, candidate_work) = run(true);
        assert_eq!(expected, b"(parcel 7, 7)\n");
        assert_eq!(out, expected);
        assert_eq!(work, candidate_work);
        assert_eq!(candidate.vm_direct_calls, 1);
        assert_eq!(candidate.vm_ordinary_blocks, 2);
        assert_eq!(candidate.vm_variant_constructions, 1);
    }
}

#[test]
fn vocatio_checked_factory_result_keeps_escaping_environments_on_the_vm() {
    let syntax = parse(
        r#"make(seed:n):n->n := \x -> + seed x
run(seed:n,x:n):n := @ (make seed) x
! =>
    + (run 7n 13n) (run 31n 11n)
"#,
    )
    .unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: crate::ExecutionBackend| {
            backend.during(|| {
                watch::during(|| {
                    prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut Vec::new(),
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                        .unwrap()
                })
            })
        };
        let (reference, _, work) = run(crate::ExecutionBackend::Hir);
        let (actual, metrics, actual_work) = run(crate::ExecutionBackend::Vm);
        assert_eq!(actual.status, 62);
        assert_eq!(actual.status, reference.status);
        assert_eq!(actual_work.unwrap().work_units, work.unwrap().work_units);
        assert_eq!(metrics.vm_indirect_calls, 2);
        assert_eq!(metrics.vm_closure_constructions, 2);
        assert_eq!(metrics.hir_dispatches, 0);
        assert_eq!(metrics.hir_root_action_entries, 0);
    }
}

#[test]
fn vocatio_indirect_return_shape_keeps_inner_authored_guard_through_tail_transfer() {
    use super::mensura::observing_shape_attempts;
    const SHAPED: &str = r#"<< arr
leaf(a:array[z | ~f...],p:[n]):array[z | ~f...] := arr.axes p a
middle(a:array[z | ~f...],p:[n]):array[z | ~f...] := @ (@ &leaf a) p
outer(a:array[z | ~f...],p:[n]):array[z | ~f...] := @ (@ &middle a) p
matrix := form [2n 3n] [1z 2z 3z 4z 5z 6z]
!^ =>
    ! print (,. (outer matrix [1n 2n]))
"#;
    for (axes, expected) in [("[1n 2n]", true), ("[2n 1n]", false)] {
        let source = SHAPED.replace("[1n 2n]", axes);
        let syntax = parse(&source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |vm| {
                let mut output = Vec::new();
                let (result, attempts) = observing_shape_attempts(|| {
                    with_registrum(vm, || {
                        watch::during(|| {
                            prepared.run_with_host_execution_metrics(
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
                        })
                    })
                });
                (result, output, attempts)
            };
            let (reference, reference_output, _) = run(false);
            let (actual, output, [_input, returned]) = run(true);
            assert_eq!(output, reference_output);
            if expected {
                let (actual, metrics, work) = actual.unwrap();
                let (reference, _, reference_work) = reference.unwrap();
                assert_eq!(output, b"[1 2 3 4 5 6]\n");
                assert_eq!(actual.status, reference.status);
                assert_eq!(work.unwrap().work_units, reference_work.unwrap().work_units);
                assert_eq!(metrics.vm_shape_calls, 2);
                assert_eq!(metrics.vm_shape_returns, 2);
                assert_eq!(metrics.vm_partial_calls, 2);
                assert!(metrics.vm_tail_transfers >= 2);
            } else {
                let actual = actual.unwrap_err();
                assert_eq!(actual, reference.unwrap_err());
                assert_eq!(returned, Some(actual.start));
                assert!(actual
                    .message
                    .contains("array result frame axis 1 dimension mismatch"));
            }
        }
    }
}

#[test]
fn vocatio_verified_choice_accepts_both_a_partial_and_a_saturated_factory() {
    let syntax = parse(
        r#"add(a:n,b:n):n := + a b
curry(a:n):n->n := \b -> * a b
pick(flag:b):n->n->n := ? flag &add &curry
run(flag:b):n := @ (@ (pick flag) 3n) 4n
! =>
    + (run 1b) (run 0b)
"#,
    )
    .unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: crate::ExecutionBackend| {
            backend.during(|| {
                watch::during(|| {
                    prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut Vec::new(),
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                        .unwrap()
                })
            })
        };
        let (reference, _, work) = run(crate::ExecutionBackend::Hir);
        let (actual, metrics, actual_work) = run(crate::ExecutionBackend::Vm);
        assert_eq!(actual.status, 19);
        assert_eq!(actual.status, reference.status);
        assert_eq!(actual_work.unwrap().work_units, work.unwrap().work_units);
        assert_eq!(metrics.vm_indirect_calls, 4);
        assert_eq!(metrics.vm_partial_calls, 1);
        assert_eq!(metrics.vm_closure_constructions, 1);
        assert_eq!(metrics.hir_dispatches, 0);
        assert_eq!(metrics.hir_root_action_entries, 0);
    }
}

#[test]
fn vocatio_selected_shape_obligation_is_checked_only_for_the_chosen_branch() {
    const SOURCE: &str = r#"<< arr
kept(a:array[z | ~f...],p:[n]):array[z | ~f...] := a
turned(a:array[z | ~f...],p:[n]):array[z | ~f...] := arr.axes p a
pick(flag:b):array[z]->[n]->array[z] := ? flag &kept &turned
run(a:array[z],flag:b):array[z] := @ (@ (pick flag) a) [2n 1n]
matrix := form [2n 3n] [1z 2z 3z 4z 5z 6z]
!^ =>
    ! print (,. (run matrix 1b))
    ! print (,. (run matrix 0b))
"#;
    let syntax = parse(SOURCE).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            let mut output = Vec::new();
            let (result, attempts) = super::mensura::observing_shape_attempts(|| {
                with_registrum(vm, || {
                    watch::during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                        )
                    })
                })
            });
            (result.unwrap_err(), output, attempts)
        };
        let (expected, reference, _) = run(false);
        let (actual, output, [_input, returned]) = run(true);
        assert_eq!(actual, expected);
        assert_eq!(output, reference);
        assert_eq!(output, b"[1 2 3 4 5 6]\n");
        assert_eq!(returned, Some(actual.start));
        assert!(actual
            .message
            .contains("array result frame axis 1 dimension mismatch"));
    }
}

#[test]
fn vocatio_authored_tuple_surplus_is_owned_and_finishes_all_operands_before_any_stage() {
    const SUCCESS: &str = r#"make(x:n):n->n->n := \y -> \n -> + (+ x y) n
run(x:n):n := @@ &make (x,4n,5n)
! =>
    run 3n
"#;
    const ORDER: &str = r#"fail_first(unused:n):n->n :=
    bad := // 1n 0n
    \x -> + bad x
fail_operand(unused:n):n := // 2n 0n
run(unused:()):n := @@ &fail_first (3n, fail_operand 6n)
! =>
    run ()
"#;
    for (source, status, at) in [
        (SUCCESS.to_owned(), Some(12), None),
        (ORDER.to_owned(), None, Some("// 2n 0n")),
        (
            ORDER.replace("fail_operand 6n", "6n"),
            None,
            Some("// 1n 0n"),
        ),
    ] {
        let syntax = parse(&source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: crate::ExecutionBackend| {
                backend.during(|| {
                    watch::during(|| {
                        prepared.run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut Vec::new(),
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                    })
                })
            };
            let reference = run(crate::ExecutionBackend::Hir);
            let actual = run(crate::ExecutionBackend::Vm);
            if let Some(status) = status {
                let (reference, _, work) = reference.unwrap();
                let (actual, metrics, actual_work) = actual.unwrap();
                assert_eq!(actual.status, status);
                assert_eq!(actual.status, reference.status);
                assert_eq!(actual_work.unwrap().work_units, work.unwrap().work_units);
                assert_eq!(metrics.vm_indirect_calls, 3);
                assert_eq!(metrics.vm_closure_constructions, 2);
                assert_eq!(metrics.hir_dispatches, 0);
                assert_eq!(metrics.hir_root_action_entries, 0);
            } else {
                let error = actual.unwrap_err();
                assert_eq!(error, reference.unwrap_err());
                assert!(error.message.contains("division by zero"));
                assert_eq!(error.start, source.find(at.unwrap()).unwrap());
            }
        }
    }
}

#[test]
fn vocatio_tuple_final_stage_preserves_its_shaped_tail_and_authored_fault() {
    const SOURCE: &str = r#"<< arr
leaf(a:array[z | ~f...],p:[n]):array[z | ~f...] := arr.axes p a
middle(a:array[z | ~f...],p:[n]):array[z | ~f...] := @ (@ &leaf a) p
make(unused:n):array[z]->[n]->array[z] := &middle
run(a:array[z],p:[n]):array[z] := @@ &make (7n,a,p)
matrix := form [2n 3n] [1z 2z 3z 4z 5z 6z]
!^ =>
    ! print (,. (run matrix [1n 2n]))
    ! print (,. (run matrix [2n 1n]))
"#;
    let syntax = parse(SOURCE).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            let mut output = Vec::new();
            let (result, attempts) = super::mensura::observing_shape_attempts(|| {
                with_registrum(vm, || {
                    watch::during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                        )
                    })
                })
            });
            (result.unwrap_err(), output, attempts)
        };
        let (expected, reference, _) = run(false);
        let (actual, output, [_input, returned]) = run(true);
        assert_eq!(actual, expected);
        assert_eq!(output, reference);
        assert_eq!(output, b"[1 2 3 4 5 6]\n");
        assert_eq!(returned, Some(actual.start));
        assert!(actual
            .message
            .contains("array result frame axis 1 dimension mismatch"));
    }
}

#[test]
fn vocatio_returned_callable_retains_concrete_optional_evidence_but_not_open_context() {
    const CLOSED: &str = r#"lift(x:n):?n := @1 x
make(base:n):n->?n := \delta -> lift (+ base delta)
run(n:n):n := ?! (@ (make 10n) n)
! =>
    run 5n
"#;
    const OPEN: &str = r#"make(s:n):(n->~m[n]) | applicative ~m := \x -> @1 (+ s x)
run(n:n):n := ?! (@ (make 10n) n)
! =>
    run 5n
"#;
    for (source, closed) in [(CLOSED, true), (OPEN, false)] {
        let syntax = parse(source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: crate::ExecutionBackend| {
                backend.during(|| {
                    watch::during(|| {
                        prepared.run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut Vec::new(),
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                    })
                })
            };
            let (reference, _, work) = run(crate::ExecutionBackend::Hir).unwrap();
            let actual = run(crate::ExecutionBackend::Vm);
            assert_eq!(reference.status, 15);
            if closed {
                let (result, metrics, actual_work) = actual.unwrap();
                assert_eq!(result.status, reference.status);
                assert_eq!(actual_work.unwrap().work_units, work.unwrap().work_units);
                assert!(metrics.vm_closed_optional_calls > 0);
                assert_eq!(metrics.hir_dispatches, 0);
                assert_eq!(metrics.hir_root_action_entries, 0);
            } else {
                assert!(actual
                    .unwrap_err()
                    .message
                    .contains("VM backend cannot own"));
            }
        }
    }
}

#[test]
fn vocatio_closed_result_callable_inherits_each_concrete_lexical_constructor() {
    let source = include_str!("../../../../tests/fixtures/captura-ii/inherited-constructor.flx");
    let syntax = parse(source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: crate::ExecutionBackend| {
            backend.during(|| {
                watch::during(|| {
                    prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut Vec::new(),
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                        .unwrap()
                })
            })
        };
        let (reference, _, work) = run(crate::ExecutionBackend::Hir);
        let (result, metrics, actual_work) = run(crate::ExecutionBackend::Vm);
        let (preview, preview_metrics, preview_work) = run(crate::ExecutionBackend::Preview);
        assert_eq!(reference.status, 10);
        assert_eq!(result.status, reference.status);
        assert_eq!(preview.status, reference.status);
        assert_eq!(
            preview_work.unwrap().work_units,
            work.as_ref().unwrap().work_units
        );
        assert_eq!(preview_metrics.hir_root_action_entries, 1);
        assert_eq!(actual_work.unwrap().work_units, work.unwrap().work_units);
        assert_eq!(metrics.vm_contextual_injections, 2);
        assert_eq!(metrics.vm_closure_constructions, 2);
        assert_eq!(metrics.vm_indirect_calls, 2);
        assert_eq!(metrics.hir_dispatches, 0);
        assert_eq!(metrics.hir_root_action_entries, 0);
    }
}

#[test]
fn vocatio_outside_constructor_cohort_refuses_before_entry_effects() {
    const SOURCE: &str = r#"as_result(x:n):n^s := ^1 x
via(anchor:~m[n], instrument:~m[n], x:n):n | applicative ~m := x
make(anchor:~m[n]):(n->n) | applicative ~m := \ x ->
    via anchor (@1 x) x
run(x:n):n := + (@ (make (as_result 1n)) x) (@ (make [1n]) x)
!^ =>
    ! print "entry ran"
    run 5n
"#;
    let syntax = parse(SOURCE).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: crate::ExecutionBackend| {
            let mut output = Vec::new();
            let result = backend.during(|| {
                watch::during(|| {
                    prepared.run_with_host_options(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                    )
                })
            });
            (result, output)
        };
        let (reference, output) = run(crate::ExecutionBackend::Hir);
        assert_eq!(reference.unwrap().status, 10);
        assert_eq!(output, b"entry ran\n");
        let (refused, output) = run(crate::ExecutionBackend::Vm);
        assert!(refused
            .unwrap_err()
            .message
            .contains("VM backend cannot own"));
        assert!(output.is_empty());
    }
}

#[test]
fn vocatio_formals_imported_shape_guards_preserve_exact_argument_and_return_failures() {
    let positive =
        include_str!("../../../../tests/fixtures/transitus/vocatio-formals/shaped-import.flx");
    let input_fault =
        include_str!("../../../../tests/fixtures/transitus/vocatio-formals/shaped-input-fault.flx");
    let output_fault = include_str!(
        "../../../../tests/fixtures/transitus/vocatio-formals/shaped-result-fault.flx"
    );
    let donor_fault =
        include_str!("../../../../tests/fixtures/transitus/vocatio-formals/shaped-donor-fault.flx");
    let nontail_fault = include_str!(
        "../../../../tests/fixtures/transitus/vocatio-formals/shaped-nontail-fault.flx"
    );
    for (source, failure) in [
        (positive, None),
        (
            input_fault,
            Some("array argument 1 axis 2 dimension mismatch: expected 2, got 3"),
        ),
        (
            output_fault,
            Some("array result frame axis 1 dimension mismatch: expected 2, got 3"),
        ),
        (
            donor_fault,
            Some("array result frame axis 1 dimension mismatch: expected 2, got 3"),
        ),
        (
            nontail_fault,
            Some("array result frame axis 1 dimension mismatch: expected 2, got 3"),
        ),
    ] {
        let syntax = parse(source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: crate::ExecutionBackend| {
                let mut output = Vec::new();
                let result = backend.during(|| {
                    prepared.run_with_host_execution_metrics(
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
                });
                (result, output)
            };
            let (reference, expected) = run(crate::ExecutionBackend::Hir);
            let (actual, output) = run(crate::ExecutionBackend::Vm);
            assert_eq!(output, expected);
            if let Some(failure) = failure {
                let actual = actual.unwrap_err();
                assert_eq!(actual, reference.unwrap_err());
                assert!(actual.message.contains(failure), "{actual:?}");
            } else {
                let (reference, _, work) = reference.unwrap();
                let (actual, metrics, actual_work) = actual.unwrap();
                assert_eq!(output, b"array [2 2] [1 3 2 4]\n");
                assert_eq!(actual.status, reference.status);
                assert_eq!(actual_work.unwrap().work_units, work.unwrap().work_units);
                assert_eq!(metrics.vm_shape_calls, 2);
                assert_eq!(metrics.vm_shape_returns, 2);
                assert_eq!(metrics.hir_root_action_entries, 0);
                assert_eq!(metrics.hir_dispatches, 0);
            }
        }
    }
}

#[test]
fn vocatio_formals_imported_shape_guards_reject_uncontracted_sibling_before_startup() {
    let source = include_str!(
        "../../../../tests/fixtures/transitus/vocatio-formals/shaped-uncontracted.flx"
    );
    let syntax = parse(source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: crate::ExecutionBackend| {
            let mut output = Vec::new();
            let result = backend.during(|| {
                prepared.run_with_host_execution_metrics(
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
            });
            (result, output)
        };
        let (hir, output) = run(crate::ExecutionBackend::Hir);
        assert!(hir.is_ok(), "{hir:?}");
        assert_eq!(output, b"before\narray [2 2] [1 3 2 4]\n");
        let (vm, output) = run(crate::ExecutionBackend::Vm);
        assert!(output.is_empty());
        let error = vm.unwrap_err();
        assert!(
            error.message.contains("cannot own this program entry"),
            "{error:?}"
        );
    }
}
