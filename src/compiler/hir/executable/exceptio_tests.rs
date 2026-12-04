use super::*;

const SCRIPT: &str =
    include_str!("../../../../tests/fixtures/effects/exceptions/verified_control.flx");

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
