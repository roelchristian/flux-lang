//! Admission tests, including forged witnesses rejected before execution.
use super::*;
use crate::hir::{lower, LiftMode};

fn checked_hir(source: &str) -> HirProgram {
    let program = crate::parser::parse(source).unwrap();
    let names = crate::resolve::resolve(&program).unwrap();
    let types = crate::infer::infer(&program, &names).unwrap();
    lower(&program, &types, &names).unwrap()
}

#[test]
fn shape_safe_access_rejects_forged_scalar_output_types() {
    let ir = checked_hir(
        r#"<< "arr"
value := arr.get [1n] (form [2n] [4z 8z])
"#,
    );
    validate(&ir).unwrap();
    for output in [
        Type::Prim(Prim::S),
        Type::Optional(Box::new(Type::Prim(Prim::Z))),
        Type::Never,
    ] {
        let mut forged = ir.clone();
        forged
            .arena
            .iter_mut()
            .find(|node| {
                matches!(
                    node.kind,
                    ExprKind::Call(Target::Builtin(CoreOp::ArrayGet), _)
                )
            })
            .unwrap()
            .ty = output;
        assert!(validate(&forged)
            .unwrap_err()
            .message
            .contains("HIR dense-array operation"));
    }
}

#[test]
fn shape_safe_access_rejects_forged_primitive_references() {
    let mut forged = checked_hir(
        r#"<< "arr"
access : [n] -> array[z] -> ?z := &arr.at
"#,
    );
    let reference = forged
        .arena
        .iter_mut()
        .find(|node| {
            matches!(
                node.kind,
                ExprKind::Reference(Target::Builtin(CoreOp::ArrayAt))
            )
        })
        .unwrap();
    reference.kind = ExprKind::Reference(Target::Builtin(CoreOp::ArrayGet));
    assert!(validate(&forged)
        .unwrap_err()
        .message
        .contains("arr.get requires a direct call"));
}

#[test]
fn shape_safe_access_keeps_defensive_runtime_bounds_checks() {
    let mut forged = checked_hir(
        r#"<< "arr"
value := arr.get [1n] (form [2n] [4z 8z])
!^ =>
    ! print value
"#,
    );
    let coordinate = forged
        .arena
        .iter_mut()
        .find(|node| matches!(&node.kind, ExprKind::Literal(crate::hir::Literal::Numeric(raw)) if raw.as_ref() == "1n"))
        .unwrap();
    coordinate.kind = ExprKind::Literal(crate::hir::Literal::Numeric("3n".into()));
    validate(&forged).unwrap();
    let mut output = Vec::new();
    let failure = crate::hir_eval::run_with_output(&forged, &mut output).unwrap_err();
    assert!(failure
        .message
        .contains("arr.get shape proof disagrees with runtime coordinates"));
    assert!(output.is_empty());
}

#[test]
fn shaped_input_admission_checks_each_result_branch_against_its_own_type() {
    use crate::core::shape::{CallableShape, Dimension, Refinement};

    let mut ir = checked_hir("echo(x: ?(array[z | 2] ^ s)): ?(array[z] ^ s) := x");
    validate(&ir).unwrap();
    let &id = ir.shape_contracts.keys().next().unwrap();
    let array = Box::new(Refinement::Array(Box::new([Dimension::Exact(2)])));
    ir.shape_contracts.insert(
        id,
        CallableShape {
            broadcast: None,
            inputs: vec![Some(Refinement::Optional(Box::new(Refinement::Result {
                success: None,
                failure: Some(array),
            })))],
            output: None,
        }
        .into(),
    );
    assert!(validate(&ir)
        .unwrap_err()
        .message
        .contains("invalid HIR array shape input contract"));
}

#[test]
fn computed_result_require_witnesses_from_unconditional_input_slots() {
    use crate::core::shape::{DimOp, Dimension, Operand, Refinement};

    let mut ir = checked_hir("copy(x: array[z | ~n]): array[z | (+ ~n 0)] := x");
    validate(&ir).unwrap();
    let contract = ir.shape_contracts.values_mut().next().unwrap();
    std::sync::Arc::make_mut(contract).output =
        Some(Refinement::Array(Box::new([Dimension::Computed(
            DimOp::Add,
            Operand::Slot(1),
            Operand::Exact(0),
        )])));
    assert!(validate(&ir)
        .unwrap_err()
        .message
        .contains("invalid HIR computed array result contract"));
    let mut output = Vec::new();
    assert!(crate::hir_eval::run_with_output(&ir, &mut output).is_err());
    assert!(output.is_empty());
}

#[test]
fn nested_dimension_contracts_reject_forged_size_and_unbound_slots() {
    use crate::core::shape::{DimOp, Dimension, Operand, Refinement, MAX_DIMENSION_DEPTH};
    let ir = checked_hir("copy(x: array[z | ~n]): array[z | (+ (+ ~n 0) 0)] := x");
    validate(&ir).unwrap();

    let add = |a, b| Operand::Computed(DimOp::Add, Box::new(a), Box::new(b));
    let too_deep =
        (0..MAX_DIMENSION_DEPTH).fold(Operand::Slot(0), |expr, _| add(expr, Operand::Exact(0)));
    let too_wide = (0..7).fold(Operand::Slot(0), |expr, _| add(expr.clone(), expr));
    let missing_slot = add(Operand::Slot(1), Operand::Exact(0));
    let overflow = add(Operand::Exact(usize::MAX as u64), Operand::Exact(1));
    for operand in [too_deep, too_wide, missing_slot, overflow] {
        let mut bad = ir.clone();
        let contract = bad.shape_contracts.values_mut().next().unwrap();
        std::sync::Arc::make_mut(contract).output =
            Some(Refinement::Array(Box::new([Dimension::Computed(
                DimOp::Add,
                Operand::Slot(0),
                operand,
            )])));
        assert!(validate(&bad).unwrap_err().message.contains("invalid HIR"));
        let mut output = Vec::new();
        assert!(crate::hir_eval::run_with_output(&bad, &mut output).is_err());
        assert!(output.is_empty());
    }
}

#[test]
fn framed_result_requires_a_direct_input_witness() {
    use crate::core::shape::{Dimension, Refinement};
    let mut ir = checked_hir("carry(x: array[z | ~fr... 2]): array[z | ~fr... 2] := x");
    validate(&ir).unwrap();
    let contract = ir.shape_contracts.values_mut().next().unwrap();
    std::sync::Arc::make_mut(contract).inputs[0] =
        Some(Refinement::Array(Box::new([Dimension::Exact(2)])));
    assert!(validate(&ir)
        .unwrap_err()
        .message
        .contains("invalid HIR computed array result contract or frame"));
    let mut output = Vec::new();
    assert!(crate::hir_eval::run_with_output(&ir, &mut output).is_err());
    assert!(output.is_empty());
}

#[test]
fn framed_result_witness_must_match_its_lexical_frame_slot() {
    use crate::core::shape::{Dimension, FrameId, Refinement, MAX_FRAMES};

    let ir = checked_hir(
        "pick(a: array[z | ~left... 2], b: array[z | ~right... 2]): array[z | ~right... 2] := b",
    );
    validate(&ir).unwrap();
    for (slot, change_input) in [(2, false), (MAX_FRAMES, false), (MAX_FRAMES, true)] {
        let mut bad = ir.clone();
        let contract = bad.shape_contracts.values_mut().next().unwrap();
        let contract = std::sync::Arc::make_mut(contract);
        let forged = Some(Refinement::FramedArray(
            FrameId(slot),
            Box::new([Dimension::Exact(2)]),
        ));
        if change_input {
            contract.inputs[1] = forged;
        } else {
            contract.output = forged;
        }
        assert!(validate(&bad).unwrap_err().message.contains("invalid HIR"));
        let mut output = Vec::new();
        assert!(crate::hir_eval::run_with_output(&bad, &mut output).is_err());
        assert!(output.is_empty());
    }
}

#[test]
fn broadcast_frame_relations_reject_forged_source_and_result_ids() {
    use crate::core::shape::{BroadcastFrame, FrameId, MAX_FRAMES};
    let program = crate::parser::parse(
        "pick(a: [|z | ~left...], b: [|z | ~right...]): [|z | ~out...] | broadcast ~left ~right ~out := + a b",
    ).unwrap();
    let names = crate::resolve::resolve(&program).unwrap();
    let types = crate::infer::infer(&program, &names).unwrap();
    let hir = lower(&program, &types, &names).unwrap();
    validate(&hir).unwrap();

    for [left, right, output] in [
        [0, 0, 2],
        [0, 2, 1],
        [0, 1, 0],
        [0, 1, 3],
        [0, 1, MAX_FRAMES],
    ] {
        let mut bad = hir.clone();
        let contract = bad.shape_contracts.values_mut().next().unwrap();
        std::sync::Arc::make_mut(contract).broadcast = Some(BroadcastFrame {
            left: FrameId(left),
            right: FrameId(right),
            output: FrameId(output),
        });
        assert!(validate(&bad).unwrap_err().message.contains("invalid HIR"));
        let mut output = Vec::new();
        assert!(crate::hir_eval::run_with_output(&bad, &mut output).is_err());
        assert!(output.is_empty());
    }
}

#[test]
fn dense_pointwise_plans_are_checked_before_execution() {
    let ir = checked_hir("a := form [1n] [1z]\nb := + a a\nc := + a 1z\nd := + 1z a\ne := -: a\n");
    validate(&ir).unwrap();
    let modes = ir
        .groups
        .iter()
        .flatten()
        .filter_map(|d| ir.node(d.body).lift_mode)
        .collect::<Vec<_>>();
    assert_eq!(
        modes,
        [
            LiftMode::ArrayPair,
            LiftMode::LeftArray,
            LiftMode::RightArray,
            LiftMode::LeftArray
        ]
    );
    let mut forged = ir.clone();
    let i = forged
        .arena
        .iter()
        .position(|node| node.lift_mode == Some(LiftMode::ArrayPair))
        .unwrap();
    forged.arena[i].lift_mode = Some(LiftMode::Pairwise);
    assert!(validate(&forged)
        .unwrap_err()
        .message
        .contains("lifting evidence"));
    forged.arena[i].lift_mode = Some(LiftMode::ArrayPair);
    forged.arena[i].ty = Type::Prim(Prim::Z);
    assert!(validate(&forged)
        .unwrap_err()
        .message
        .contains("result shape"));
}

#[test]
fn a_forged_array_callable_signature_is_not_admitted() {
    let mut ir = checked_hir("f:[n]->[z]->array[z] := &form\ng:array[z]->[n] := &dim\n");
    validate(&ir).unwrap();
    let node = ir
        .arena
        .iter_mut()
        .find(|node| {
            matches!(
                node.kind,
                ExprKind::Reference(Target::Builtin(CoreOp::ArrayForm))
            )
        })
        .unwrap();
    node.ty = Type::Fun(Box::new(Type::Prim(Prim::N)), Box::new(Type::Prim(Prim::Z)));
    assert!(validate(&ir)
        .unwrap_err()
        .message
        .contains("incomplete HIR dense-array callable type"));
}
#[test]
fn symbolic_action_map_is_lowered_and_admitted_by_its_static_context() {
    let ir = checked_hir(
        r#"<< "act"
inc(x:z):z := + x 1z
mapped:!z := @: &inc (act.pure 2z)
mapper:(z->z)->!z->!z := &@:
"#,
    );
    validate(&ir).unwrap();
    for reference in [false, true] {
        let mut forged = ir.clone();
        let target = forged
            .arena
            .iter_mut()
            .find_map(|node| match &mut node.kind {
                ExprKind::Reference(t @ Target::Builtin(CoreOp::ActionMap)) if reference => Some(t),
                ExprKind::Call(t @ Target::Builtin(CoreOp::ActionMap), _) if !reference => Some(t),
                _ => None,
            })
            .expect("action map operation must be statically selected");
        *target = Target::Builtin(CoreOp::Map);
        assert!(validate(&forged)
            .unwrap_err()
            .message
            .contains("HIR contextual operation"));
    }
}

#[test]
fn present_keeps_its_checked_optional_type_for_a_diverging_payload() {
    let source = r#"stopped : z^s := ^ =>
    unused : ?z := ?1 (^: "stopped")
    9z
"#;
    let program = crate::parser::parse(source).unwrap();
    let names = crate::resolve::resolve(&program).unwrap();
    let types = crate::infer::infer(&program, &names).unwrap();
    let ir = lower(&program, &types, &names).unwrap();
    validate(&ir).unwrap();
    assert!(ir.arena.iter().any(|node| {
        matches!(
            &node.kind,
            ExprKind::Call(Target::Builtin(CoreOp::Present), args)
                if ir.node(args[0]).ty == Type::Never
                    && node.ty == Type::Optional(Box::new(Type::Prim(Prim::Z)))
        )
    }));
}

#[test]
fn contextual_unit_lowers_to_concrete_checked_calls_and_references() {
    let ir = checked_hir(
        "a:?z := @1 3z\nb:z^s := @1 4z\nc:!z := @1 5z\nd:[z] := @1 6z\nunit:z->[z] := &@1",
    );
    validate(&ir).unwrap();
    for expected in [
        CoreOp::Present,
        CoreOp::ResultSuccess,
        CoreOp::ActionPure,
        CoreOp::SequencePure,
    ] {
        assert!(ir.arena.iter().any(|node| matches!(
            node.kind,
            ExprKind::Call(Target::Builtin(op), _) if op == expected
        )));
    }

    let mut forged = ir.clone();
    let reference = forged
        .arena
        .iter_mut()
        .find(|node| {
            matches!(
                node.kind,
                ExprKind::Reference(Target::Builtin(CoreOp::SequencePure))
            )
        })
        .expect("first-class contextual unit selects a concrete sequence operation");
    reference.ty = Type::Fun(Box::new(Type::Prim(Prim::Z)), Box::new(Type::Prim(Prim::S)));
    assert!(validate(&forged)
        .unwrap_err()
        .message
        .contains("HIR contextual operation"));

    let mut forged = ir;
    let target = forged
        .arena
        .iter_mut()
        .find_map(|node| match &mut node.kind {
            ExprKind::Call(target @ Target::Builtin(CoreOp::SequencePure), _) => Some(target),
            _ => None,
        })
        .unwrap();
    *target = Target::Builtin(CoreOp::ContextPure);
    assert!(validate(&forged)
        .unwrap_err()
        .message
        .contains("concrete identity"));
}

#[test]
fn operatoria_admission_rejects_unresolved_aliases_and_wrong_endomorphisms() {
    let ir = checked_hir(
        "step(x:z):z := + x 1z\nmodify := @** 3n &step\napplied := @:: (?1 &step) (?1 7z)",
    );
    validate(&ir).unwrap();
    let mut forged = ir.clone();
    let apply = forged
        .arena
        .iter_mut()
        .find_map(|node| match &mut node.kind {
            ExprKind::Call(target @ Target::Builtin(CoreOp::OptAp), _) => Some(target),
            _ => None,
        })
        .expect("contextual application must select optional apply");
    *apply = Target::Builtin(CoreOp::ContextApply);
    assert!(validate(&forged)
        .unwrap_err()
        .message
        .contains("concrete identity"));

    let mut forged = ir;
    let iteration = forged
        .arena
        .iter_mut()
        .find(|n| matches!(n.kind, ExprKind::Call(Target::Builtin(CoreOp::Iterate), _)))
        .expect("modifier must contain a checked iteration");
    iteration.ty = Type::Prim(Prim::S);
    assert!(validate(&forged)
        .unwrap_err()
        .message
        .contains("checked signature"));
}

#[test]
fn forged_contextus_callback_payloads_and_error_arms_are_rejected() {
    let ir = checked_hir(
        r#"<< "act"
<< "res"
inc(x:z):z := + x 1z
ready_fn:(z->z)^s := ^1 &inc
ready_arg:z^s := ^1 4z
applied:z^s := res.ap ready_fn ready_arg
apply:((z->z)^s)->(z^s)->(z^s) := &res.ap
bind:(z->!z)->!z->!z := &act.bind
"#,
    );
    validate(&ir).unwrap();
    for (op, reference) in [
        (CoreOp::ResAp, false),
        (CoreOp::ResAp, true),
        (CoreOp::ActionBind, true),
    ] {
        let mut forged = ir.clone();
        let node = forged
            .arena
            .iter_mut()
            .find(|node| match node.kind {
                ExprKind::Call(Target::Builtin(target), _) => !reference && target == op,
                ExprKind::Reference(Target::Builtin(target)) => reference && target == op,
                _ => false,
            })
            .unwrap();
        let mut ty = &mut node.ty;
        if reference {
            for _ in 0..2 {
                let Type::Fun(_, next) = ty else {
                    panic!("expected fully checked callable type")
                };
                ty = next;
            }
        }
        match ty {
            Type::Result(_, err) | Type::Action(err) => **err = Type::Prim(Prim::R),
            _ => panic!("expected contextual output type"),
        }
        assert!(validate(&forged)
            .unwrap_err()
            .message
            .contains("HIR contextual operation"));
    }
}

#[test]
fn optional_choice_rejects_forged_callback_evidence() {
    let ir = checked_hir(
        r#"<< "opt"
fallback(u:()):?z := ?1 9z
result := opt.or_else &fallback (?1 7z)
reference:(()->?z)->?z->?z := &opt.or_else
"#,
    );
    validate(&ir).unwrap();
    for reference in [false, true] {
        let mut forged = ir.clone();
        let node = forged
            .arena
            .iter_mut()
            .find(|node| match node.kind {
                ExprKind::Call(Target::Builtin(CoreOp::OptOrElse), _) => !reference,
                ExprKind::Reference(Target::Builtin(CoreOp::OptOrElse)) => reference,
                _ => false,
            })
            .unwrap();
        let mut output = &mut node.ty;
        if reference {
            for _ in 0..2 {
                let Type::Fun(_, rest) = output else {
                    panic!("expected fully checked optional-or-else signature")
                };
                output = rest;
            }
        }
        let Type::Optional(item) = output else {
            panic!("expected optional result")
        };
        **item = Type::Prim(Prim::S);
        assert!(validate(&forged)
            .unwrap_err()
            .message
            .contains("HIR contextual operation"));
    }
}

#[test]
fn derived_contextual_operations_reject_forged_return_payloads() {
    let ir = checked_hir(
        r#"
<< "res" : result
<< "act"
both(a:z, b:z):z := + a b
item : z^s := ^1 3z
lifted : z^s := result.lift2 &both item item
nested : !(!z) := act.pure (act.pure 1z)
joined : !z := act.join nested
lift : (z->z->z) -> (z^s) -> (z^s) -> (z^s) := &result.lift2
join : !(!z) -> !z := &act.join
"#,
    );
    validate(&ir).unwrap();
    for (op, reference, arity) in [
        (CoreOp::ResLift2, false, 3),
        (CoreOp::ResLift2, true, 3),
        (CoreOp::ActionJoin, false, 1),
        (CoreOp::ActionJoin, true, 1),
    ] {
        let mut forged = ir.clone();
        let node = forged
            .arena
            .iter_mut()
            .find(|node| match node.kind {
                ExprKind::Call(Target::Builtin(target), _) => !reference && target == op,
                ExprKind::Reference(Target::Builtin(target)) => reference && target == op,
                _ => false,
            })
            .unwrap();
        let mut ty = &mut node.ty;
        if reference {
            for _ in 0..arity {
                let Type::Fun(_, next) = ty else {
                    panic!("expected fully checked callable type")
                };
                ty = next;
            }
        }
        match ty {
            Type::Result(ok, _) | Type::Action(ok) => **ok = Type::Prim(Prim::R),
            _ => panic!("expected contextual output type"),
        }
        assert!(validate(&forged)
            .unwrap_err()
            .message
            .contains("HIR contextual operation"));
    }
}

#[test]
fn fallible_action_signatures_validate_directly_and_as_references() {
    let ir = checked_hir(
        r#"
<< "act"
render(x:z):s := "mapped"
next(x:z):!(s^s) := act.pure (^1 "next")
source:!(z^s) := act.pure (^1 7z)
mapped:!(s^s) := act.map_result &render source
bound:!(s^s) := act.bind_result &next source
traversed:!([s]^s) := act.traverse_result &next [7z]
map:(z->s)->!(z^s)->!(s^s) := &act.map_result
bind:(z->!(s^s))->!(z^s)->!(s^s) := &act.bind_result
traverse:(z->!(s^s))->[z]->!([s]^s) := &act.traverse_result
"#,
    );
    validate(&ir).unwrap();

    for (op, reference) in [
        (CoreOp::ActionMapResult, false),
        (CoreOp::ActionMapResult, true),
        (CoreOp::ActionBindResult, false),
        (CoreOp::ActionBindResult, true),
        (CoreOp::ActionTraverseResult, false),
        (CoreOp::ActionTraverseResult, true),
    ] {
        for forge_error in [false, true] {
            let mut forged = ir.clone();
            let node = forged
                .arena
                .iter_mut()
                .find(|node| match node.kind {
                    ExprKind::Call(Target::Builtin(target), _) => !reference && target == op,
                    ExprKind::Reference(Target::Builtin(target)) => reference && target == op,
                    _ => false,
                })
                .unwrap();
            let mut ty = &mut node.ty;
            if reference {
                for _ in 0..2 {
                    let Type::Fun(_, next) = ty else {
                        panic!("expected fully checked callable type");
                    };
                    ty = next;
                }
            }
            let Type::Action(inner) = ty else {
                panic!("expected action output");
            };
            let Type::Result(payload, error) = inner.as_mut() else {
                panic!("expected result payload");
            };
            if forge_error {
                **error = Type::Prim(Prim::R);
            } else {
                **payload = Type::Prim(Prim::Z);
            }
            assert!(validate(&forged)
                .unwrap_err()
                .message
                .contains("HIR contextual operation"));
        }
    }
}

#[test]
fn nominal_action_conversion_and_forcing_require_independent_evidence() {
    let ir = checked_hir(
        r#"
<< "actopt"
<< "act"
raw : !(?z) := act.pure (?1 1z)
wrapped := actopt.wrap raw
!^ =>
    ! print (! actopt.unwrap wrapped)
"#,
    );
    validate(&ir).unwrap();

    let mut confuse_conversion = ir.clone();
    let wrap = confuse_conversion
        .arena
        .iter_mut()
        .find(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::ActOptWrap), _)
            )
        })
        .unwrap();
    let ExprKind::Call(target, _) = &mut wrap.kind else {
        unreachable!()
    };
    *target = Target::Builtin(CoreOp::ActOptUnwrap);
    assert!(validate(&confuse_conversion)
        .unwrap_err()
        .message
        .contains("HIR contextual operation"));

    let mut force_wrapper = ir.clone();
    let direct_force = force_wrapper
        .arena
        .iter_mut()
        .find(|node| {
            node.ty == Type::Optional(Box::new(Type::Prim(Prim::Z)))
                && matches!(
                    node.kind,
                    ExprKind::Call(Target::Builtin(CoreOp::Execute), _)
                )
        })
        .unwrap();
    let ExprKind::Call(_, args) = &direct_force.kind else {
        unreachable!()
    };
    let unwrap_id = args[0];
    force_wrapper.arena[unwrap_id.0].ty = Type::actopt(Type::Prim(Prim::Z));
    assert!(validate(&force_wrapper)
        .unwrap_err()
        .message
        .contains("HIR contextual operation"));
}
#[test]
fn composed_action_signatures_reject_forged_direct_and_first_class_outputs() {
    let ir = checked_hir(
        r#"
<< "act" : effects
render(x:z):s := "rendered"
next(x:z):!(?s) := effects.pure (?1 "next")
optional:!(?z) := effects.pure (?1 7z)
function:!(?(z->s)) := effects.pure (?1 &render)
result:!(z^s) := effects.pure (^1 7z)
result_function:!((z->s)^s) := effects.pure (^1 &render)

mapped := effects.map_optional &render optional
bound := effects.bind_optional &next optional
applied := effects.ap_optional function optional
traversed := effects.traverse_optional &next [7z]
collected := effects.collect_optional [optional]
result_applied := effects.ap_result result_function result
result_collected := effects.collect_result [result]

map:(z->s)->!(?z)->!(?s) := &effects.map_optional
bind:(z->!(?s))->!(?z)->!(?s) := &effects.bind_optional
apply:!(?(z->s))->!(?z)->!(?s) := &effects.ap_optional
traverse:(z->!(?s))->[z]->!(?[s]) := &effects.traverse_optional
collect:[!(?z)]->!(?[z]) := &effects.collect_optional
apply_result:!((z->s)^s)->!(z^s)->!(s^s) := &effects.ap_result
collect_result:[!(z^s)]->!([z]^s) := &effects.collect_result
"#,
    );
    validate(&ir).unwrap();

    for (op, arity) in [
        (CoreOp::ActionMapOptional, 2),
        (CoreOp::ActionBindOptional, 2),
        (CoreOp::ActionApOptional, 2),
        (CoreOp::ActionTraverseOptional, 2),
        (CoreOp::ActionCollectOptional, 1),
        (CoreOp::ActionApResult, 2),
        (CoreOp::ActionCollectResult, 1),
    ] {
        for reference in [false, true] {
            let mut forged = ir.clone();
            let node = forged
                .arena
                .iter_mut()
                .find(|node| match node.kind {
                    ExprKind::Call(Target::Builtin(target), _) => !reference && target == op,
                    ExprKind::Reference(Target::Builtin(target)) => reference && target == op,
                    _ => false,
                })
                .unwrap();
            let mut ty = &mut node.ty;
            if reference {
                for _ in 0..arity {
                    let Type::Fun(_, next) = ty else {
                        panic!("expected fully checked callable type")
                    };
                    ty = next;
                }
            }
            let Type::Action(inner) = ty else {
                panic!("expected action output");
            };
            match inner.as_mut() {
                Type::Optional(item) => **item = Type::Prim(Prim::R),
                Type::Result(_, error) => **error = Type::Prim(Prim::R),
                _ => panic!("expected composed action"),
            }
            assert!(validate(&forged)
                .unwrap_err()
                .message
                .contains("HIR contextual operation"));
        }
    }
}

#[test]
fn sequence_product_signatures_reject_forged_output_shapes_or_payloads() {
    let ir = checked_hir(
        r#"
<< "seq" : alternatives
choose(x:z):[s] := ["x"]
collected := alternatives.collect [[1z] [2z]]
traversed := @>/ &choose [1z 2z]
collect : [[z]] -> [[z]] := &alternatives.collect
traverse : (z -> [s]) -> [z] -> [[s]] := &alternatives.traverse
"#,
    );
    validate(&ir).unwrap();
    for (op, arity) in [(CoreOp::SeqCollect, 1), (CoreOp::SeqTraverse, 2)] {
        for reference in [false, true] {
            for forged_output in [
                Type::Seq(Box::new(Type::Prim(Prim::Z))),
                Type::Seq(Box::new(Type::Seq(Box::new(Type::Prim(Prim::R))))),
            ] {
                let mut forged = ir.clone();
                let node = forged
                    .arena
                    .iter_mut()
                    .find(|node| match node.kind {
                        ExprKind::Call(Target::Builtin(target), _) => !reference && target == op,
                        ExprKind::Reference(Target::Builtin(target)) => reference && target == op,
                        _ => false,
                    })
                    .unwrap();
                let mut ty = &mut node.ty;
                if reference {
                    for _ in 0..arity {
                        let Type::Fun(_, next) = ty else {
                            panic!("expected checked callable");
                        };
                        ty = next;
                    }
                }
                *ty = forged_output;
                assert!(validate(&forged)
                    .unwrap_err()
                    .message
                    .contains("HIR contextual operation"));
            }
        }
    }
}

#[test]
fn traversal_shape_and_result_error_layers_are_independently_admitted() {
    let ir = checked_hir(
        r#"
<< "res"
callback(x:z):q^z := ^1 1q
source:z^s := ^1 3z
direct := @>/ &callback source
reference : (z -> q^z) -> (z^s) -> (q^s)^z := &res.traverse
"#,
    );
    validate(&ir).unwrap();
    for reference in [false, true] {
        for forged in [
            Type::Result(
                Box::new(Type::Optional(Box::new(Type::Prim(Prim::Q)))),
                Box::new(Type::Prim(Prim::Z)),
            ),
            Type::Result(
                Box::new(Type::Result(
                    Box::new(Type::Prim(Prim::Q)),
                    Box::new(Type::Prim(Prim::Z)),
                )),
                Box::new(Type::Prim(Prim::Z)),
            ),
            Type::Result(
                Box::new(Type::Result(
                    Box::new(Type::Prim(Prim::Q)),
                    Box::new(Type::Prim(Prim::S)),
                )),
                Box::new(Type::Prim(Prim::S)),
            ),
        ] {
            let mut modified = ir.clone();
            let node = modified
                .arena
                .iter_mut()
                .find(|node| match node.kind {
                    ExprKind::Call(Target::Builtin(CoreOp::ResTraverse), _) => !reference,
                    ExprKind::Reference(Target::Builtin(CoreOp::ResTraverse)) => reference,
                    _ => false,
                })
                .unwrap();
            let mut ty = &mut node.ty;
            if reference {
                for _ in 0..2 {
                    let Type::Fun(_, next) = ty else {
                        panic!("expected checked callable");
                    };
                    ty = next;
                }
            }
            *ty = forged;
            assert!(validate(&modified)
                .unwrap_err()
                .message
                .contains("HIR contextual operation"));
        }
    }
}

#[test]
fn dense_traversal_rejects_forged_sequence_reconstruction_for_calls_and_references() {
    let ir = checked_hir(
        r#"
<< "arr"
callback(x:z):?q := ?1 (/ x 2z)
source := form [2n] [1z 3z]
direct := @>/ &callback source
reference : (z -> ?q) -> array[z] -> ?array[q] := &@>/
"#,
    );
    validate(&ir).unwrap();
    for reference in [false, true] {
        let mut modified = ir.clone();
        let node = modified
            .arena
            .iter_mut()
            .find(|node| match node.kind {
                ExprKind::Call(Target::Builtin(CoreOp::OptTraverse), _) => !reference,
                ExprKind::Reference(Target::Builtin(CoreOp::OptTraverse)) => reference,
                _ => false,
            })
            .unwrap();
        let mut output = &mut node.ty;
        if reference {
            for _ in 0..2 {
                let Type::Fun(_, result) = output else {
                    panic!("expected traversal callable")
                };
                output = result;
            }
        }
        *output = Type::Optional(Box::new(Type::Seq(Box::new(Type::Prim(Prim::Q)))));
        let diagnostic = validate(&modified).unwrap_err();
        assert!(
            diagnostic.message.contains("HIR contextual operation"),
            "{diagnostic}"
        );
    }
}

#[test]
fn selected_fold_rejects_forged_accumulator_type() {
    let ir = checked_hir(
        r#"
chosen : ?z := ?1 3z
direct := /: &+ 1z chosen
reference : (z -> z -> z) -> z -> ?z -> z := &/:
"#,
    );
    validate(&ir).unwrap();
    for reference in [false, true] {
        let mut modified = ir.clone();
        let node = modified
            .arena
            .iter_mut()
            .find(|node| match node.kind {
                ExprKind::Call(Target::Builtin(CoreOp::Fold), _) => !reference,
                ExprKind::Reference(Target::Builtin(CoreOp::Fold)) => reference,
                _ => false,
            })
            .unwrap();
        let mut ty = &mut node.ty;
        if reference {
            for _ in 0..3 {
                let Type::Fun(_, next) = ty else {
                    panic!("expected fold callable");
                };
                ty = next;
            }
        }
        *ty = Type::Prim(Prim::S);
        assert!(validate(&modified)
            .unwrap_err()
            .message
            .contains("HIR contextual operation"));
    }
}

#[test]
fn forged_tensor_outputs_cannot_fool_direct_or_reference_admission() {
    let ir = checked_hir(
        r#"<< "arr"
a:array[z] := form [1] [2z]
b:array[d] := form [1] [2.50d]
selected:?array[z] := arr.gather 1 [1] a
gather:n->[n]->array[z]->?array[z] := &arr.gather
contracted:array[d] := arr.contract [1] [1] a b
contract:[n]->[n]->array[z]->array[d]->array[d] := &arr.contract
"#,
    );
    validate(&ir).unwrap();
    for (target, reference, forged_output) in [
        (
            CoreOp::ArrayGather,
            false,
            Type::dense_array(Type::Prim(Prim::Z)),
        ),
        (
            CoreOp::ArrayGather,
            true,
            Type::Optional(Box::new(Type::dense_array(Type::Prim(Prim::R)))),
        ),
        (
            CoreOp::ArrayContract,
            false,
            Type::dense_array(Type::Prim(Prim::R)),
        ),
        (
            CoreOp::ArrayContract,
            true,
            Type::dense_array(Type::Prim(Prim::Z)),
        ),
    ] {
        let mut forged = ir.clone();
        let node = forged
            .arena
            .iter_mut()
            .find(|node| match node.kind {
                ExprKind::Reference(Target::Builtin(op)) => reference && op == target,
                ExprKind::Call(Target::Builtin(op), _) => !reference && op == target,
                _ => false,
            })
            .unwrap();
        let mut ty = &mut node.ty;
        if reference {
            let arity = builtins::for_operation(target).unwrap().arity;
            for _ in 0..arity {
                let Type::Fun(_, next) = ty else {
                    panic!("expected callable type");
                };
                ty = next;
            }
        }
        *ty = forged_output;
        let diagnostic = validate(&forged).unwrap_err();
        assert!(
            diagnostic.message.contains("HIR tensor operation"),
            "{diagnostic}"
        );
    }
}

#[test]
fn tensor_admission_links_callback_inputs_to_array_element_types() {
    let ir = checked_hir(
        r#"<< "arr"
an:array[n] := form [1] [1n]
az:array[z] := form [1] [2z]
convert(x:array[n], y:array[z]):s := "cell"
cells:array[s] := arr.rank2 [0 0] &convert an az
rank:[n]->(array[n]->array[z]->s)->array[n]->array[z]->array[s] := &arr.rank2
"#,
    );
    validate(&ir).unwrap();
    for reference in [false, true] {
        let mut forged = ir.clone();
        let callback = if reference {
            let node = forged
                .arena
                .iter_mut()
                .find(|node| {
                    matches!(
                        node.kind,
                        ExprKind::Reference(Target::Builtin(CoreOp::ArrayRankPair))
                    )
                })
                .unwrap();
            let Type::Fun(_, args) = &mut node.ty else {
                panic!("expected checked ranks");
            };
            let Type::Fun(callback, _) = args.as_mut() else {
                panic!("expected checked callback");
            };
            callback.as_mut()
        } else {
            let callback = forged
                .arena
                .iter()
                .find_map(|node| match &node.kind {
                    ExprKind::Call(Target::Builtin(CoreOp::ArrayRankPair), args) => Some(args[1]),
                    _ => None,
                })
                .unwrap();
            &mut forged.arena[callback.0].ty
        };
        let Type::Fun(_, rest) = callback else {
            panic!("expected curried callback");
        };
        let Type::Fun(right, _) = rest.as_mut() else {
            panic!("expected second callback input");
        };
        **right = Type::dense_array(Type::Prim(Prim::R));
        let diagnostic = validate(&forged).unwrap_err();
        assert!(
            diagnostic.message.contains("HIR tensor operation"),
            "{diagnostic}"
        );
    }
}

#[test]
fn forged_statistical_summary_cannot_change_a_field_domain() {
    let mut ir = checked_hir("<< stat\nsummary := stat.describe [1q 2q]\n");
    validate(&ir).unwrap();
    let summary = ir
        .arena
        .iter_mut()
        .find(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::StatDescribe), _)
            )
        })
        .unwrap();
    let Type::Record(row) = &mut summary.ty else {
        panic!("stat.describe must return the checked record");
    };
    let (_, field) = row
        .fields
        .iter_mut()
        .find(|(name, _)| name == "variance")
        .unwrap();
    *field = Type::Optional(Box::new(Type::Prim(Prim::R)));
    let diagnostic = validate(&ir).unwrap_err();
    assert!(
        diagnostic.message.contains("HIR stat.describe signature"),
        "{diagnostic}"
    );
}

#[test]
fn forged_algebra_result_and_reference_domains_are_rejected() {
    let ir = checked_hir(
        r#"<<"lin"
m:array[n] := form [1 1] [2]
det:z^linerr := lin.det m
f:array[n]->z^linerr := &lin.det
"#,
    );
    validate(&ir).unwrap();
    for reference in [false, true] {
        let mut forged = ir.clone();
        let node = forged
            .arena
            .iter_mut()
            .find(|node| match node.kind {
                ExprKind::Reference(Target::Builtin(CoreOp::LinDet)) => reference,
                ExprKind::Call(Target::Builtin(CoreOp::LinDet), _) => !reference,
                _ => false,
            })
            .unwrap();
        let value = match &mut node.ty {
            Type::Fun(_, out) => out.as_mut(),
            result => result,
        };
        let Type::Result(ok, _) = value else {
            panic!("expected a checked fallible determinant")
        };
        **ok = Type::Prim(Prim::Q);
        let diagnostic = validate(&forged).unwrap_err();
        assert!(
            diagnostic.message.contains("HIR lin.det signature"),
            "{diagnostic}"
        );
    }
}
#[test]
fn forged_string_arithmetic_witnesses_are_rejected() {
    let base = checked_hir(
        r#"a := + "x" "y"
b := +/ ["z"]
add:s->s->s := &+
cat:[s]->s := &+/
"#,
    );
    validate(&base).unwrap();
    for op in [CoreOp::Add, CoreOp::Sum] {
        let mut forged = base.clone();
        let call = forged
                .arena
                .iter_mut()
                .find(|node| matches!(node.kind, ExprKind::Call(Target::Builtin(actual), _) if actual == op))
                .unwrap();
        let at = call.span;
        call.ty = Type::Prim(Prim::Z);
        if op == CoreOp::Add {
            call.evidence = Some(Operation::Numeric {
                operator: "+".into(),
                result: call.ty.clone(),
            });
        }
        let diagnostic = validate(&forged).unwrap_err();
        assert!(
            diagnostic.message.contains("HIR string monoid signature"),
            "{diagnostic}"
        );
        assert_eq!(diagnostic.structured().unwrap().primary, at);

        let mut forged = base.clone();
        let reference = forged
                .arena
                .iter_mut()
                .find(|node| matches!(node.kind, ExprKind::Reference(Target::Builtin(actual)) if actual == op))
                .unwrap();
        let Type::Fun(first, _) = &mut reference.ty else {
            panic!("a checked reference must have a function type");
        };
        **first = Type::Prim(Prim::Z);
        let at = reference.span;
        let diagnostic = validate(&forged).unwrap_err();
        assert!(
            diagnostic.message.contains("HIR string monoid signature"),
            "{diagnostic}"
        );
        assert_eq!(diagnostic.structured().unwrap().primary, at);
    }
}

#[test]
fn forged_complex_arithmetic_and_projections_are_rejected() {
    let base = checked_hir(
        r#"<<"cx"
a := cx.make 1 2
b := + a a
f:cx->cx->cx := &/
re:cx->r := &cx.re
"#,
    );
    validate(&base).unwrap();
    for variant in [CoreOp::Add, CoreOp::Div, CoreOp::CxRe] {
        let mut forged = base.clone();
        let node = forged
            .arena
            .iter_mut()
            .find(|node| match node.kind {
                ExprKind::Reference(Target::Builtin(op))
                | ExprKind::Call(Target::Builtin(op), _) => op == variant,
                _ => false,
            })
            .unwrap();
        let real = Type::Prim(Prim::R);
        match (&mut node.kind, &mut node.ty) {
            (ExprKind::Call(_, _), ty) => {
                *ty = real.clone();
                let Some(Operation::Numeric { result, .. }) = &mut node.evidence else {
                    panic!("expected arithmetic witness")
                };
                *result = real;
            }
            (ExprKind::Reference(_), Type::Fun(first, _)) => **first = real,
            _ => panic!("expected a checked complex operation"),
        }
        let diagnostic = validate(&forged).unwrap_err();
        assert!(
            diagnostic.message.contains("HIR complex arithmetic")
                || diagnostic.message.contains("HIR cx.re signature"),
            "{diagnostic}"
        );
    }
}

#[test]
fn arrow_fold_until_admits_only_checked_accumulator_and_continuation_signatures() {
    let hir = checked_hir(
        r#"
<< "arrow"
row :: { id:z }
all(a:z, batch:#row):z := + a (+/ .id batch)
until(a:z, batch:#row):(z,b) := (+ a (+/ .id batch), 0b)
always := arrow.fold "fixture.arrow" 0z &all
limited := arrow.fold_until "fixture.arrow" 0z &until
a : s -> z -> (z -> #row -> z) -> !(z^dataerr) := &arrow.fold
b : s -> z -> (z -> #row -> (z,b)) -> !(z^dataerr) := &arrow.fold_until
"#,
    );
    validate(&hir).unwrap();
    for (operation, replacement) in [
        (CoreOp::ArrowFold, CoreOp::ArrowFoldUntil),
        (CoreOp::ArrowFoldUntil, CoreOp::ArrowFold),
    ] {
        for reference in [false, true] {
            let mut forged = hir.clone();
            let target = forged
                .arena
                .iter_mut()
                .find_map(|node| match &mut node.kind {
                    ExprKind::Reference(Target::Builtin(op)) if reference && *op == operation => {
                        Some(op)
                    }
                    ExprKind::Call(Target::Builtin(op), _) if !reference && *op == operation => {
                        Some(op)
                    }
                    _ => None,
                })
                .expect("the compiler selects the checked operation");
            *target = replacement;
            assert!(validate(&forged)
                .unwrap_err()
                .message
                .contains("HIR relational or structured I/O signature"));
        }
    }

    for (step, error) in [
        (
            Type::Tuple(vec![Type::Prim(Prim::Z), Type::Prim(Prim::N)]),
            "non-Boolean continuation",
        ),
        (
            Type::Tuple(vec![Type::Prim(Prim::N), Type::Prim(Prim::B)]),
            "mismatched accumulator",
        ),
    ] {
        let mut forged = hir.clone();
        let reference = forged
            .arena
            .iter_mut()
            .find(|node| {
                matches!(
                    node.kind,
                    ExprKind::Reference(Target::Builtin(CoreOp::ArrowFoldUntil))
                )
            })
            .unwrap();
        let Type::Fun(_, tail) = &mut reference.ty else {
            panic!("path operand absent");
        };
        let Type::Fun(_, tail) = tail.as_mut() else {
            panic!("seed operand absent");
        };
        let Type::Fun(callback, _) = tail.as_mut() else {
            panic!("callback operand absent");
        };
        let Type::Fun(_, tail) = callback.as_mut() else {
            panic!("callback seed operand absent");
        };
        let Type::Fun(_, out) = tail.as_mut() else {
            panic!("callback batch operand absent");
        };
        **out = step;
        assert!(
            validate(&forged)
                .unwrap_err()
                .message
                .contains("HIR relational or structured I/O signature"),
            "{error} did not fail structured signature admission",
        );
    }
}

#[test]
fn clock_operation_admission_rechecks_wall_and_monotonic_domains() {
    let ir = checked_hir(
        r#"<< "clock"
wall := clock.now
tick := clock.monotonic
"#,
    );
    validate(&ir).unwrap();
    let mut forged = ir.clone();
    let wall = forged
        .arena
        .iter_mut()
        .find(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::ClockNow), _)
                    | ExprKind::Reference(Target::Builtin(CoreOp::ClockNow))
            )
        })
        .expect("checked wall-clock action");
    match &mut wall.kind {
        ExprKind::Call(target, _) | ExprKind::Reference(target) => {
            *target = Target::Builtin(CoreOp::ClockMonotonic);
        }
        _ => unreachable!(),
    }
    assert!(validate(&forged)
        .unwrap_err()
        .message
        .contains("structured I/O signature"));
}

#[test]
fn collection_comprehensions_recheck_constructor_result_types_on_admission() {
    for (source, target, forged_type, diagnostic) in [
        (
            "items := #{. : * . . ; [1z 2z]}",
            CoreOp::ComprehensionDictionary,
            Type::Dict(Box::new(Type::Prim(Prim::Z)), Box::new(Type::Prim(Prim::B))),
            "invalid HIR dictionary projection types",
        ),
        (
            "items := #[(., * . .) ; [1z 2z]]",
            CoreOp::TableRows,
            Type::Prim(Prim::B),
            "invalid HIR table row projection",
        ),
    ] {
        let parsed = crate::parser::parse(source).unwrap();
        let names = crate::resolve::resolve(&parsed).unwrap();
        let types = crate::infer::infer(&parsed, &names).unwrap();
        let mut ir = lower(&parsed, &types, &names).unwrap();
        validate(&ir).unwrap();
        let constructor = ir
            .arena
            .iter_mut()
            .find(|node| matches!(&node.kind, ExprKind::Call(Target::Builtin(op), _) if *op == target))
            .unwrap();
        constructor.ty = forged_type;
        constructor.table_schema = None;
        let err = validate(&ir).unwrap_err();
        assert!(err.message.contains(diagnostic), "{err}");
    }
}

#[test]
fn direct_composed_force_requires_the_original_outcome_payload() {
    let program = crate::parser::parse(
        r#"
<< "act"
raw : !(?z) := act.pure (?1 1z)
wrapped : !<?z> := !< raw
!^ =>
    ! print (! wrapped)
"#,
    )
    .unwrap();
    let names = crate::resolve::resolve(&program).unwrap();
    let types = crate::infer::infer(&program, &names).unwrap();
    let mut ir = lower(&program, &types, &names).unwrap();
    validate(&ir).unwrap();
    let direct_force = ir
        .arena
        .iter_mut()
        .find(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::Execute), _)
            ) && matches!(node.ty, Type::Optional(_))
        })
        .unwrap();
    direct_force.ty = Type::Optional(Box::new(Type::Prim(Prim::S)));
    assert!(validate(&ir)
        .unwrap_err()
        .message
        .contains("HIR contextual operation"));
}

#[test]
fn derived_inclusive_scans_recheck_equal_input_output_and_binary_callback() {
    for (source, expected) in [
        (
            "diff/2 => -\nvalue := diff\\ [10z 2z]",
            CoreOp::InclusiveScan,
        ),
        (
            "diff/2 => -\nvalue := diff\\[1] (form [2n 1n] [10z 2z])",
            CoreOp::ArrayInclusiveScanAxis,
        ),
    ] {
        let parsed = crate::parser::parse(source).unwrap();
        let names = crate::resolve::resolve(&parsed).unwrap();
        let types = crate::infer::infer(&parsed, &names).unwrap();
        let mut ir = lower(&parsed, &types, &names).unwrap();
        validate(&ir).unwrap();
        let (scan, fn_id) = ir
            .arena
            .iter()
            .enumerate()
            .find_map(|(i, node)| match &node.kind {
                ExprKind::Call(Target::Builtin(op), args) if *op == expected => {
                    Some((i, args[args.len() - 2]))
                }
                _ => None,
            })
            .unwrap();
        let mut wrong_result = ir.clone();
        wrong_result.arena[scan].ty = Type::Never;
        assert!(validate(&wrong_result).is_err());
        ir.arena[fn_id.0].ty = Type::Prim(Prim::B);
        assert!(validate(&ir).is_err());
    }
}

#[test]
fn generic_tensor_contraction_independently_checks_pair_reducer_and_optional_result() {
    fn function(first: Type, second: Type, result: Type) -> Type {
        Type::Fun(
            Box::new(first),
            Box::new(Type::Fun(Box::new(second), Box::new(result))),
        )
    }

    let (n, z, b, s) = (Prim::N, Prim::Z, Prim::B, Prim::S);
    let (n, z, b, s) = (Type::Prim(n), Type::Prim(z), Type::Prim(b), Type::Prim(s));
    let axes = Type::Seq(Box::new(n));
    let left = Type::dense_array(z.clone());
    let right = Type::dense_array(s.clone());
    let good = [
        axes.clone(),
        axes,
        function(b.clone(), b.clone(), b.clone()),
        function(z.clone(), s.clone(), b.clone()),
        left,
        right,
    ];
    let optional = Type::dense_array(Type::Optional(Box::new(b.clone())));
    let check = |input: &[Type], output: &Type| {
        let input: Vec<_> = input.iter().collect();
        dense_signature(
            CoreOp::ArrayDerivedContract,
            &input,
            output,
            Span::default(),
        )
    };
    check(&good, &optional).unwrap();
    assert!(check(&good, &Type::dense_array(b.clone())).is_err());
    assert!(check(&good, &Type::Never).is_err());
    for (position, forged) in [
        (0, Type::Seq(Box::new(z.clone()))),
        (1, Type::Seq(Box::new(s.clone()))),
        (2, function(b.clone(), b.clone(), z.clone())),
        (3, function(s.clone(), z.clone(), b.clone())),
        (4, Type::Seq(Box::new(z))),
        (5, Type::dense_array(b)),
    ] {
        let mut edited = good.clone();
        edited[position] = forged;
        assert!(
            check(&edited, &optional).is_err(),
            "accepted forged operand {position}"
        );
    }
    let mut exits = good;
    exits[4] = Type::Never;
    check(&exits, &Type::Never).unwrap();
}

#[test]
fn paired_sequence_map_independently_checks_mapper_and_source_types() {
    let source = "pair(a:z,b:s):s := b\nx := +/pair [1z] [\"one\"]";
    let parsed = crate::parser::parse(source).unwrap();
    let names = crate::resolve::resolve(&parsed).unwrap();
    let types = crate::infer::infer(&parsed, &names).unwrap();
    let ir = lower(&parsed, &types, &names).unwrap();
    validate(&ir).unwrap();
    let (map, [mapper, left, right]): (_, [crate::hir::ExprId; 3]) = ir
        .arena
        .iter()
        .enumerate()
        .find_map(|(i, node)| match &node.kind {
            ExprKind::Call(Target::Builtin(CoreOp::SequencePairMap), args) => {
                Some((i, args.as_slice().try_into().unwrap()))
            }
            _ => None,
        })
        .expect("paired sequence map lowered directly");
    let wrong = Type::Prim(Prim::B);
    for id in [map, mapper.0, left.0, right.0] {
        let mut forged = ir.clone();
        forged.arena[id].ty = wrong.clone();
        assert!(validate(&forged).is_err(), "accepted forged node {id}");
    }
}

#[test]
fn aligned_application_independently_rejects_forged_operand_and_result_evidence() {
    let source = "pair(a:z,b:s):s := b\nx := @:2 pair [1z] [\"one\"]";
    let parsed = crate::parser::parse(source).unwrap();
    let names = crate::resolve::resolve(&parsed).unwrap();
    let types = crate::infer::infer(&parsed, &names).unwrap();
    let ir = lower(&parsed, &types, &names).unwrap();
    validate(&ir).unwrap();
    let (map, [callback, source]): (_, [crate::hir::ExprId; 2]) = ir
        .arena
        .iter()
        .enumerate()
        .find_map(|(i, node)| match &node.kind {
            ExprKind::Call(Target::Builtin(CoreOp::AlignedMap), args) => {
                Some((i, args.as_slice().try_into().unwrap()))
            }
            _ => None,
        })
        .expect("aligned map lowers to one checked operation");
    for id in [map, callback.0, source.0] {
        let mut forged = ir.clone();
        forged.arena[id].ty = Type::Prim(Prim::B);
        assert!(validate(&forged).is_err(), "accepted forged node {id}");
    }
}

#[test]
fn intrinsic_multi_axis_sum_rejects_a_forged_scalar_result() {
    let program = crate::parser::parse("value := +/[*] [|[1z 2z] [3z 4z]]\n").unwrap();
    let names = crate::resolve::resolve(&program).unwrap();
    let types = crate::infer::infer(&program, &names).unwrap();
    let mut forged = lower(&program, &types, &names).unwrap();
    validate(&forged).unwrap();
    forged
        .arena
        .iter_mut()
        .find(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::ArraySumAxes), _)
            )
        })
        .unwrap()
        .ty = Type::Prim(Prim::Z);
    assert!(validate(&forged)
        .unwrap_err()
        .message
        .contains("HIR dense-array operation"));
}

#[test]
fn symbolic_ravel_elaborates_to_checked_kernel_and_rejects_forged_evidence() {
    let parsed = crate::parser::parse("x := :[] [|1z 2z]").unwrap();
    let names = crate::resolve::resolve(&parsed).unwrap();
    let types = crate::infer::infer(&parsed, &names).unwrap();
    let ir = lower(&parsed, &types, &names).unwrap();
    validate(&ir).unwrap();
    let i = ir
        .arena
        .iter()
        .position(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::ArrayRavel), _)
            )
        })
        .expect("surface materialization selects the checked ravel kernel");

    let mut incompatible = ir.clone();
    incompatible.arena[i].ty = Type::Seq(Box::new(Type::Prim(Prim::B)));
    assert!(validate(&incompatible).is_err());

    let mut unresolved = ir;
    let ExprKind::Call(target, _) = &mut unresolved.arena[i].kind else {
        unreachable!()
    };
    *target = Target::Builtin(CoreOp::MaterializeSequence);
    assert!(validate(&unresolved).is_err());
}

#[test]
fn counted_products_and_dictionary_entry_stages_recheck_shapes() {
    for (source, operation) in [
        ("out := *.3 [1z] [\"tag\"] [0b]", CoreOp::SequenceZipProduct),
        (
            "out := *:3 [1z] [\"tag\"] [0b]",
            CoreOp::SequenceCartesianProduct,
        ),
        (
            "out := [(k, v) ; (k, v): #{\"x\": 1z}]",
            CoreOp::ComprehensionEntries,
        ),
    ] {
        let syntax = crate::parser::parse(source).unwrap();
        let names = crate::resolve::resolve(&syntax).unwrap();
        let types = crate::infer::infer(&syntax, &names).unwrap();
        let hir = lower(&syntax, &types, &names).unwrap();
        validate(&hir).unwrap();
        let index = hir
            .arena
            .iter()
            .position(|node| {
                matches!(
                    node.kind,
                    ExprKind::Call(Target::Builtin(op), _) if op == operation
                )
            })
            .expect("checked product or entry generator");
        let mut forged = hir.clone();
        forged.arena[index].ty = Type::Seq(Box::new(Type::Prim(Prim::Z)));
        assert!(validate(&forged).is_err(), "{operation:?}");
    }
}

#[test]
fn scalar_lifting_independently_checks_the_callee_and_all_lifted_equations() {
    let program =
        checked_hir("<< cx\nadd(a:z,b:z):z := + a b\nx := add [1z] 2z\ny := cx.make 1r [2r]\n");
    validate(&program).unwrap();
    let targets: Vec<_> = program
        .arena
        .iter()
        .enumerate()
        .filter_map(|(index, node)| match (&node.evidence, &node.kind) {
            (Some(Operation::ScalarLift), ExprKind::Call(_, args)) => Some((index, args[0])),
            _ => None,
        })
        .collect();
    assert_eq!(targets.len(), 2);
    for (index, argument) in targets {
        let mut forged = program.clone();
        forged.arena[index].evidence = None;
        assert!(validate(&forged).is_err());
        let mut forged = program.clone();
        forged.arena[index].callee_type = Some(Type::Prim(Prim::Z));
        assert!(validate(&forged).is_err());
        let mut forged = program.clone();
        forged.arena[index].ty = Type::dense_array(Type::Prim(Prim::Z));
        assert!(validate(&forged).is_err());
        let mut forged = program.clone();
        forged.arena[argument.0].ty = Type::Seq(Box::new(Type::Prim(Prim::B)));
        assert!(validate(&forged).is_err());
    }
}

#[test]
fn complex_conversion_rejects_forged_domains_and_result_shapes() {
    let ir = checked_hir("bad_input := 1b\nconverted := :cx [1z 2z]\n");
    validate(&ir).unwrap();
    let call = ir
        .arena
        .iter()
        .position(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::ToComplex), _)
            )
        })
        .unwrap();
    for output in [
        Type::Seq(Box::new(Type::Prim(Prim::R))),
        Type::Prim(Prim::Cx),
        Type::Never,
    ] {
        let mut malformed = ir.clone();
        malformed.arena[call].ty = output;
        assert!(validate(&malformed)
            .unwrap_err()
            .message
            .contains("HIR :cx conversion"));
    }
    let mut malformed = ir.clone();
    let ExprKind::Call(_, args) = &ir.arena[call].kind else {
        unreachable!();
    };
    let ExprKind::Sequence(items) = &ir.arena[args[0].0].kind else {
        unreachable!();
    };
    for item in items {
        malformed.arena[item.0].kind = ExprKind::Literal(crate::hir::Literal::Bool(true));
        malformed.arena[item.0].ty = Type::Prim(Prim::B);
    }
    malformed.arena[args[0].0].ty = Type::Seq(Box::new(Type::Prim(Prim::B)));
    assert!(validate(&malformed)
        .unwrap_err()
        .message
        .contains("does not satisfy num"));
}

#[test]
fn complex_power_hir_checks_exponent_for_calls_and_references() {
    let source = "<< cx\nz := cx.make 1r 1r\ndirect := ** z 2n\nref : cx -> n -> cx := &**\n";
    let checked = checked_hir(source);
    validate(&checked).unwrap();

    let mut direct = checked.clone();
    let exponent = direct
        .arena
        .iter()
        .find_map(|node| match &node.kind {
            ExprKind::Call(Target::Builtin(CoreOp::Pow), args) => Some(args[1]),
            _ => None,
        })
        .unwrap();
    direct.arena[exponent.0].ty = Type::Prim(Prim::Z);
    assert!(validate(&direct)
        .unwrap_err()
        .message
        .contains("complex base and natural exponent"));

    let mut reference = checked;
    let node = reference
        .arena
        .iter_mut()
        .find(|node| matches!(node.kind, ExprKind::Reference(Target::Builtin(CoreOp::Pow))))
        .unwrap();
    node.ty = Type::Fun(
        Box::new(Type::Prim(Prim::Cx)),
        Box::new(Type::Fun(
            Box::new(Type::Prim(Prim::R)),
            Box::new(Type::Prim(Prim::Cx)),
        )),
    );
    assert!(validate(&reference)
        .unwrap_err()
        .message
        .contains("complex base and natural exponent"));
}

#[test]
fn dense_axis_permutation_cannot_relabel_its_element_type() {
    for (source, reference) in [
        ("<< arr\nx := arr.axes [1n] (form [2n] [4z 8z])\n", false),
        (
            "<< arr\nx : [n] -> array[z] -> array[z] := &arr.axes\n",
            true,
        ),
    ] {
        let mut forged = checked_hir(source);
        validate(&forged).unwrap();
        let (i, view) = forged
            .arena
            .iter_mut()
            .enumerate()
            .find(|(_, node)| {
                matches!(
                    node.kind,
                    ExprKind::Call(Target::Builtin(CoreOp::ArrayAxes), _)
                        | ExprKind::Reference(Target::Builtin(CoreOp::ArrayAxes))
                )
            })
            .unwrap();
        let wrong = Type::dense_array(Type::Prim(Prim::Q));
        let output = if reference {
            let Type::Fun(order, rest) = &view.ty else {
                panic!("axis permutation reference")
            };
            let Type::Fun(input, _) = rest.as_ref() else {
                panic!("axis permutation input")
            };
            Type::Fun(
                order.clone(),
                Box::new(Type::Fun(input.clone(), Box::new(wrong))),
            )
        } else {
            wrong
        };
        let span = view.span;
        view.ty = output.clone();
        // Keep the declaration internally consistent with the forged result;
        // a signature check unrelated to the view must not be the rejection.
        let declaration = forged
            .groups
            .iter_mut()
            .flatten()
            .find(|d| d.body == ExprId(i))
            .unwrap();
        declaration.scheme.ty = output;
        let error = validate(&forged).unwrap_err();
        assert_eq!(error.structured().unwrap().primary, span);
        assert!(
            error.message.contains("HIR dense-array operation"),
            "{error:?}"
        );
    }
}

#[test]
fn dense_binding_independent_admission_checks_width_and_payload() {
    let valid = checked_hir("[|a b] := [|4z 8z]\n!^ =>\n    ! print (a, b)\n");
    validate(&valid).unwrap();
    let binding = valid
        .arena
        .iter()
        .position(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::ArrayBindVector), _)
            )
        })
        .unwrap();
    let mut forged = valid.clone();
    forged.arena[binding].ty = Type::Tuple(vec![Type::Prim(Prim::R); 2]);
    assert!(validate(&forged)
        .unwrap_err()
        .message
        .contains("HIR dense binding"));
    let mut forged = valid.clone();
    let ExprKind::Call(_, args) = &forged.arena[binding].kind else {
        unreachable!()
    };
    let width = args[0];
    forged.arena[width.0].kind = ExprKind::Literal(crate::hir::Literal::Numeric("3n".into()));
    assert!(validate(&forged)
        .unwrap_err()
        .message
        .contains("HIR dense binding"));
}

#[test]
fn dense_binding_defensively_rejects_a_forged_runtime_extent() {
    let mut forged =
        checked_hir("<< arr\n[|a b] := arr.sect [1n] [2n] [|4z 8z]\n!^ =>\n    ! print (a, b)\n");
    let section = forged
        .arena
        .iter()
        .find_map(|node| match &node.kind {
            ExprKind::Call(Target::Builtin(CoreOp::ArraySection), args) => Some(args[1]),
            _ => None,
        })
        .unwrap();
    let ExprKind::Sequence(counts) = &forged.node(section).kind else {
        unreachable!()
    };
    let extent = counts[0];
    forged.arena[extent.0].kind = ExprKind::Literal(crate::hir::Literal::Numeric("1n".into()));
    validate(&forged).unwrap();
    let mut output = Vec::new();
    let error = crate::hir_eval::run_with_output(&forged, &mut output).unwrap_err();
    assert!(error
        .message
        .contains("dense binding shape proof disagrees"));
    assert!(output.is_empty());
}
