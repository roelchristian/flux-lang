//! Imperium's first differential gate: nested control **inside** a selected
//! match-arm image. The scrutinee and pattern selection still belong to HIR.
use super::*;
use crate::{hir::ValuePatternKind as P, hir_eval::with_registrum, FsInput, RuntimeOptions};

const SOURCE: &str =
    include_str!("../../../../../tests/fixtures/effects/continuatio/imperium_nested.flx");

#[test]
fn source_and_image_reject_an_identically_named_sibling_binder() {
    let parsed = crate::parser::parse(SOURCE).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = ExecutableModule::admit_islands(ir).unwrap().unwrap();
    let (scope, arms) = ir
        .program()
        .arena
        .iter()
        .enumerate()
        .find_map(|(i, n)| {
            if let ExprKind::Match { arms, .. } = &n.kind {
                Some((ExprId(i), arms))
            } else {
                None
            }
        })
        .unwrap();
    let payload = |i: usize| {
        let P::Tuple(fields) = &arms[i].pattern.kind else {
            panic!("tuple selector")
        };
        let P::Optional(Some(inner)) = &fields[1].kind else {
            panic!("optional payload")
        };
        let P::Bind(symbol) = inner.kind else {
            panic!("payload binder")
        };
        symbol
    };
    let (left, right) = (payload(0), payload(1));
    assert_ne!(left, right);
    let f = image
        .functions
        .iter()
        .find(|f| f.origin == Origin::MatchArm { scope, arm: 0 })
        .unwrap();
    let read = image.code[f.start.0 as usize..f.end.0 as usize]
        .iter_mut()
        .find(
            |i| matches!(i.op, Instruction::Read { binding: Binding::Lexical(s), .. } if s == left),
        )
        .unwrap();
    let Instruction::Read { binding, .. } = &mut read.op else {
        unreachable!()
    };
    *binding = Binding::Lexical(right);
    let at = read.source;
    let span = ir.program().node(at).span;
    let image_err = verify::module(ir, &image).unwrap_err();
    assert_eq!(image_err.structured().unwrap().primary, span);
    assert!(
        image_err
            .message
            .contains("unexpected or ill-typed instruction"),
        "{image_err:?}"
    );

    let mut raw = ir.program().clone();
    raw.arena[at.0].kind = ExprKind::Load(right);
    let raw_err = ExecutionIr::admit(&raw).expect_err("a sibling binder cannot dominate this read");
    assert_eq!(raw_err.structured().unwrap().primary, span);
    assert!(
        raw_err.message.contains("outside its lexical owner"),
        "{raw_err:?}"
    );
}

#[test]
fn nested_guards_reject_in_bounds_sibling_edges_and_uninitialised_values() {
    let parsed = crate::parser::parse(SOURCE).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = ExecutableModule::admit_islands(ir).unwrap().unwrap();
    // Captura and Exceptio can also emit these source occurrences within
    // the enclosing callable. Forge the original selected-arm owner only.
    let function = image
        .functions
        .iter()
        .find(|function| {
            matches!(function.origin, Origin::MatchArm { arm: 0, .. })
                && image.code[function.start.0 as usize..function.end.0 as usize]
                    .iter()
                    .filter(|at| matches!(at.op, Instruction::BranchFalse { .. }))
                    .count()
                    == 2
        })
        .expect("selected owner containing the authored nested guards");
    let range = function.start.0 as usize..function.end.0 as usize;
    let [(outer, outer_next), (inner, inner_next)]: [(usize, Pc); 2] = range
        .clone()
        .filter_map(|pc| match image.code[pc].op {
            Instruction::BranchFalse { next, .. } => Some((pc, next)),
            _ => None,
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_ne!(outer_next, inner_next);
    let owner = image.code[inner].source;
    let span = ir.program().node(owner).span;
    assert_ne!(image.code[outer].source, owner);
    // Both destinations are valid instructions in the same function. Reusing
    // the enclosing guard's false target would skip the inner else branch.
    let saved = image.code[inner].op.clone();
    if let Instruction::BranchFalse { next, .. } = &mut image.code[inner].op {
        *next = outer_next;
    }
    let err = verify::module(ir, &image).unwrap_err();
    assert_eq!(err.structured().unwrap().primary, span);
    assert!(err.message.contains("misdirected false edge"), "{err:?}");
    image.code[inner].op = saved;

    let [(yes, yes_reg), (no, no_reg)]: [(usize, Reg); 2] = range
        .filter_map(|pc| match image.code[pc].op {
            Instruction::Move { source, .. } if image.code[pc].source == owner => {
                Some((pc, source))
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert!(yes < no);
    assert_ne!(yes_reg, no_reg);
    // The two arm values have the same scalar type. Only the selected arm's
    // own value dominates its move; the other register may be uninitialised.
    let saved = image.code[no].op.clone();
    if let Instruction::Move { source, .. } = &mut image.code[no].op {
        *source = yes_reg;
    }
    let err = verify::module(ir, &image).unwrap_err();
    assert_eq!(err.structured().unwrap().primary, span);
    assert!(
        err.message.contains("unexpected or ill-typed instruction"),
        "{err:?}"
    );
    image.code[no].op = saved;
    verify::module(ir, &image).unwrap();
}

#[test]
fn selected_arms_keep_work_failure_provenance_and_output() {
    let safe = crate::parser::parse(SOURCE).unwrap();
    let safe = prepare(&safe, Mode::Script).unwrap();
    // A pair of equally wrong engines could charge a never-entered arm.
    // Compare against deleting only that arm's untaken computation, too.
    let neutral_source = SOURCE.replace("* (* 8z 8z) 0z", "0z");
    assert_ne!(neutral_source, SOURCE);
    let neutral = crate::parser::parse(&neutral_source).unwrap();
    let neutral = prepare(&neutral, Mode::Script).unwrap();
    let failure_source = SOURCE.replace("pick (0b,?1 9z) 1b 1b", "pick (0b,?1 9z) 1b 0b");
    let failing = crate::parser::parse(&failure_source).unwrap();
    let failing = prepare(&failing, Mode::Script).unwrap();
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        let run = |prepared: &crate::semantic::Prepared, vm, budget| {
            let mut options = options;
            options.resources.max_work = budget;
            options.resources.max_exact_bits = 6;
            let mut stdout = Vec::new();
            let result = with_registrum(vm, || {
                prepared.run_with_host_execution_metrics(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut stdout,
                    options,
                    true,
                )
            });
            (
                stdout,
                result.map(|(status, events, costs)| {
                    (
                        status.status,
                        events.vm_match_selected,
                        costs.unwrap().work_units,
                    )
                }),
            )
        };
        let (out, reference) = run(&safe, false, options.resources.max_work);
        let (status, count, work) = reference.unwrap();
        assert_eq!(
            (status, count, out.as_slice()),
            (0, 0, b"(10, 11, 8, 3)\n".as_slice())
        );
        let (out_vm, image) = run(&safe, true, options.resources.max_work);
        assert_eq!(out_vm, out);
        assert_eq!(
            image.unwrap(),
            (0, 4, work),
            "all four selected bodies must run in the VM"
        );
        assert!((1..512).contains(&work));
        for budget in 1..work {
            let (out, reference) = run(&safe, false, budget);
            let (out_vm, machine) = run(&safe, true, budget);
            assert_eq!(out_vm, out, "budget={budget}");
            let expected = reference.unwrap_err();
            assert_eq!(
                expected.message,
                "R0001: prototype execution limit exhausted"
            );
            assert_eq!(machine.unwrap_err(), expected, "budget={budget}");
        }
        for vm in [false, true] {
            let (out, limited) = run(&safe, vm, work);
            assert_eq!(out, out_vm);
            assert_eq!(limited.unwrap().2, work);
            let (neutral_out, neutral_run) = run(&neutral, vm, work);
            assert_eq!(neutral_out, out);
            assert_eq!(neutral_run.unwrap().2, work);
            let (out, failed) = run(&failing, vm, options.resources.max_work);
            assert!(out.is_empty());
            let err = failed.unwrap_err();
            let primary = err.structured().unwrap().primary;
            assert_eq!(&failure_source[primary.start..primary.end], "(* 8z 8z)");
            assert!(
                err.message
                    .contains("exact numeric resource bit limit exceeded"),
                "{err:?}"
            );
        }
    }
}
