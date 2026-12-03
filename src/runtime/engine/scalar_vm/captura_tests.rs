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
