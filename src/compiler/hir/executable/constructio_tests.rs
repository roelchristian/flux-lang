use super::*;

const SCRIPT: &str = include_str!("../../../../benchmarks/qualification/transitus/constructio.flx");

#[test]
fn construction_verifier_rejects_foreign_stages_bindings_and_nominal_targets() {
    let parsed = crate::parser::parse(SCRIPT).unwrap();
    let plan = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
    let ir = plan.execution_ir();
    let mutate = |select: fn(&Construct) -> bool, rewrite: fn(&mut Construct)| {
        let mut image = lower::islands(ir).unwrap();
        verify::module(ir, &image).unwrap();
        let op = image
            .code
            .iter_mut()
            .find_map(|instruction| match &mut instruction.op {
                Instruction::Construct(op) if select(op) => Some(op),
                _ => None,
            })
            .expect("expected verified construction instruction");
        rewrite(op);
        assert!(verify::module(ir, &image).is_err(), "accepted forged step");
    };
    mutate(
        |op| matches!(op, Construct::OpenBlock(_)),
        |op| *op = Construct::OpenBlock(LayoutId::ROOT),
    );
    mutate(
        |op| matches!(op, Construct::InstallCallable { .. }),
        |op| {
            if let Construct::InstallCallable { slot, .. } = op {
                *slot = (slot.saturating_add(1)) % 2;
            }
        },
    );
    mutate(
        |op| matches!(op, Construct::PublishBinding { .. }),
        |op| {
            if let Construct::PublishBinding { slot, .. } = op {
                *slot += 1;
            }
        },
    );
    mutate(
        |op| {
            matches!(
                op,
                Construct::Push {
                    part: Part::Key,
                    ..
                }
            )
        },
        |op| {
            if let Construct::Push { part, .. } = op {
                *part = Part::Value;
            }
        },
    );
    mutate(
        |op| {
            matches!(
                op,
                Construct::Push {
                    part: Part::Value,
                    ..
                }
            )
        },
        |op| {
            if let Construct::Push { index, .. } = op {
                *index += 1;
            }
        },
    );
    mutate(
        |op| matches!(op, Construct::Variant { .. }),
        |op| {
            if let Construct::Variant { constructor, .. } = op {
                *constructor = SymbolId(constructor.0 + 1);
            }
        },
    );
    mutate(
        |op| matches!(op, Construct::TailBlock),
        |op| *op = Construct::LeaveBlock,
    );
}
