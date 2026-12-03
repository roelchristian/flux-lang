use super::*;

const SOURCE: &str = include_str!("../../../../benchmarks/continuatio_ii/vm-staged.flx");

#[test]
fn seeded_verifier_rejects_swapped_mode_target_window_and_finish() {
    let parsed = crate::parser::parse(SOURCE).unwrap();
    let checked = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
    let ir = checked.execution_ir();
    let mut image = lower::islands(ir).unwrap();
    verify::module(ir, &image).unwrap();
    let (index, plan) = image
        .sites
        .iter()
        .enumerate()
        .find_map(|(index, site)| match site.callee {
            Callee::Seeded(plan) => Some((index, plan)),
            _ => None,
        })
        .expect("admitted strict seeded site");
    let mode = match plan.mode {
        super::super::SeededMode::Fold => super::super::SeededMode::Scan,
        super::super::SeededMode::Scan => super::super::SeededMode::Fold,
    };
    for bad in [
        SeededPlan { mode, ..plan },
        SeededPlan {
            prefix: plan.element,
            ..plan
        },
        SeededPlan {
            element: SeededTarget {
                returns_shape: true,
                ..plan.element
            },
            ..plan
        },
        SeededPlan {
            element: SeededTarget {
                bound: 1,
                ..plan.element
            },
            ..plan
        },
    ] {
        image.sites[index].callee = Callee::Seeded(bad);
        assert!(verify::module(ir, &image).is_err(), "accepted {bad:?}");
    }
    image.sites[index].callee = Callee::Seeded(plan);
    image.sites[index].operands.first.0 += 1;
    assert!(verify::module(ir, &image).is_err());
    image.sites[index].operands.first.0 -= 1;
    let (position, dest) = image
        .code
        .iter()
        .enumerate()
        .find_map(|(position, op)| match op.op {
            Instruction::Call { dest, site, .. } if site.0 as usize == index => {
                Some((position, dest))
            }
            _ => None,
        })
        .expect("verified native call");
    image.code[position + 1].op = Instruction::Finish(Reg(dest.0 + 1));
    assert!(verify::module(ir, &image).is_err());
}
