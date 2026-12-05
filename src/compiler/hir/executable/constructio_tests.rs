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

#[test]
fn pipeline_verifier_rejects_foreign_stage_layout_and_operand() {
    let parsed = crate::parser::parse(include_str!(
        "../../../../tests/fixtures/consummatio/explicit-pipelines.flx"
    ))
    .unwrap();
    let prepared = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    let (index, stage, layout, operand) = image
        .code
        .iter()
        .enumerate()
        .find_map(|(index, instruction)| match instruction.op {
            Instruction::Construct(Construct::OpenPipelineStage {
                stage,
                layout,
                operand,
            }) => Some((index, stage, layout, operand)),
            _ => None,
        })
        .expect("verified pipeline stage");
    for (stage, layout, operand) in [
        (stage + 1, layout, operand),
        (stage, LayoutId::ROOT, operand),
        (stage, layout, Reg(u16::MAX)),
    ] {
        image.code[index].op = Instruction::Construct(Construct::OpenPipelineStage {
            stage,
            layout,
            operand,
        });
        assert!(verify::module(ir, &image).is_err());
    }
}

#[test]
fn reordered_startup_record_operands_require_rigid_field_identity() {
    let parsed = crate::parser::parse(
        "rows:#.{amount:?z,label:s} := #[.{label := \"left\",amount := ?1 2z}]",
    )
    .unwrap();
    let plan = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
    let ir = plan.execution_ir();
    let image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    verify::module(ir, &image).unwrap();

    let mut source = plan.hir().clone();
    let row = source
        .arena
        .iter_mut()
        .find_map(|node| match (&node.kind, &mut node.ty) {
            (ExprKind::Record(_), Type::Record(row)) => Some(row),
            _ => None,
        })
        .unwrap();
    row.fields[0].0 = "forged".into();
    assert!(verify::module(ExecutionIr::from_prepared(&source), &image).is_err());
}
