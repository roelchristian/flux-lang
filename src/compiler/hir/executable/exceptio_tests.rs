use super::*;

const SCRIPT: &str =
    include_str!("../../../../tests/fixtures/effects/exceptions/verified_control.flx");

const REORDERED: &str = r#"<< df
issue ::
    | stopped z
left := #[.{id := 1z, tag := "left"}]
right := #[.{tag := "right", id := 2z}]
fallible(unit:()):#.{id:z,tag:s} ^ issue := ^ =>
    right
pick(flag:b):#.{id:z,tag:s} :=
    ?= flag =>
        1b : left
        _ : right
conditional(flag:b):#.{id:z,tag:s} := ? flag left right
recover(flag:b):#.{id:z,tag:s} :=
    saved:#.{id:z,tag:s} ^ issue := ^ =>
        ? flag left (^: stopped 7z)
    ^= saved =>
        stopped _ : right
"#;

#[test]
fn verifier_rejects_foreign_arm_input_ordinal_and_target() {
    let parsed = crate::parser::parse(SCRIPT).unwrap();
    let plan = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
    let ir = plan.execution_ir();
    let mutate = |select: fn(&ControlEdge) -> bool, rewrite: fn(&mut ControlEdge)| {
        let mut image = lower::islands(ir).unwrap();
        verify::module(ir, &image).unwrap();
        let op = image
            .code
            .iter_mut()
            .find_map(|instruction| match &mut instruction.op {
                Instruction::Control(edge) if select(edge) => Some(edge),
                _ => None,
            })
            .expect("expected checked control edge");
        rewrite(op);
        assert!(verify::module(ir, &image).is_err());
    };
    mutate(
        |op| matches!(op, ControlEdge::Arm { .. }),
        |edge| {
            if let ControlEdge::Arm { index, .. } = edge {
                *index += 1;
            }
        },
    );
    mutate(
        |op| matches!(op, ControlEdge::Arm { .. }),
        |edge| {
            if let ControlEdge::Arm { value, .. } = edge {
                value.0 += 1;
            }
        },
    );
    mutate(
        |op| matches!(op, ControlEdge::Arm { .. }),
        |edge| {
            if let ControlEdge::Arm { next, .. } = edge {
                next.0 -= 1;
            }
        },
    );
    mutate(
        |op| matches!(op, ControlEdge::Open { .. }),
        |edge| {
            if let ControlEdge::Open { join, .. } = edge {
                join.0 -= 1;
            }
        },
    );
    mutate(
        |op| matches!(op, ControlEdge::Open { .. }),
        |edge| {
            if let ControlEdge::Open { floor, .. } = edge {
                floor.0 -= 1;
            }
        },
    );
    mutate(
        |op| matches!(op, ControlEdge::Propagate { .. }),
        |edge| {
            if let ControlEdge::Propagate { dest, .. } = edge {
                dest.0 += 1;
            }
        },
    );
}

#[test]
fn checked_control_layouts_keep_exact_success_and_sibling_edges() {
    let syntax = crate::parser::parse(REORDERED).unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let source = ir.program();
    let lower = || lower::complete_startup(ir).expect("checked reordered control results");
    let mut image = lower();
    verify::module(ir, &image).unwrap();

    let success = image
        .code
        .iter_mut()
        .filter(|located| {
            let node = source.node(located.source);
            let (
                ExprKind::Fallible {
                    tail: Some(tail), ..
                },
                Type::Result(ok, _),
            ) = (&node.kind, &node.ty)
            else {
                return false;
            };
            !control_types_match(&source.node(*tail).ty, ok, false)
        })
        .find_map(|located| match &mut located.op {
            Instruction::Control(ControlEdge::Success { value, dest }) => Some((value, *dest)),
            _ => None,
        })
        .expect("reordered lexical success");
    *success.0 = success.1;
    assert!(verify::module(ir, &image).is_err());

    let mut image = lower();
    let case = source
        .arena
        .iter()
        .position(|node| {
            matches!(&node.kind, ExprKind::Cases { otherwise, .. }
                if source.node(*otherwise).ty != Type::Never)
        })
        .map(ExprId)
        .unwrap();
    let moves: Vec<_> = image
        .code
        .iter()
        .enumerate()
        .filter_map(|(pc, located)| match located.op {
            Instruction::Move { dest, source } if located.source == case => {
                Some((pc, dest, source))
            }
            _ => None,
        })
        .collect();
    let [(_, _, left), (pc, dest, _)] = moves.as_slice() else {
        panic!("expected exact conditional siblings")
    };
    image.code[*pc].op = Instruction::Move {
        dest: *dest,
        source: *left,
    };
    assert!(verify::module(ir, &image).is_err());
}

#[test]
fn checked_control_equivalence_preserves_labels_types_and_positional_order() {
    let int = Type::Prim(Prim::Z);
    let text = Type::Prim(Prim::S);
    let record = |fields: &[(&str, Type)]| {
        Type::Table(Box::new(Type::Record(crate::types::Row {
            fields: fields
                .iter()
                .map(|(label, ty)| (label.to_string(), ty.clone()))
                .collect(),
            tail: None,
        })))
    };
    let expected = record(&[("id", int.clone()), ("tag", text.clone())]);
    let reordered = record(&[("tag", text.clone()), ("id", int.clone())]);
    assert!(!control_types_match(&reordered, &expected, false));
    assert!(control_types_match(&reordered, &expected, true));
    assert!(!control_types_match(
        &record(&[("tag", text.clone()), ("tag", text.clone())]),
        &expected,
        true,
    ));
    assert!(!control_types_match(
        &record(&[("tag", int.clone()), ("id", text.clone())]),
        &expected,
        true,
    ));
    assert!(!control_types_match(
        &Type::Optional(Box::new(reordered)),
        &expected,
        true,
    ));
    assert!(!control_types_match(
        &Type::Tuple(vec![text.clone(), int.clone()]),
        &Type::Tuple(vec![int, text]),
        true,
    ));
}
