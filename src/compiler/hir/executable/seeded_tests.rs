use super::*;

const SOURCE: &str = include_str!("../../../../tests/fixtures/streams/seeded/vm-staged.flx");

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
            first: SeededPath {
                prefix: plan.first.element,
                ..plan.first
            },
            ..plan
        },
        SeededPlan {
            first: SeededPath {
                element: SeededTarget {
                    returns_shape: true,
                    ..plan.first.element
                },
                ..plan.first
            },
            ..plan
        },
        SeededPlan {
            first: SeededPath {
                element: SeededTarget {
                    bound: 1,
                    ..plan.first.element
                },
                ..plan.first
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

const DYNAMIC: &str = include_str!("../../../../tests/fixtures/traversal/dynamic-seeded.flx");

#[test]
fn dynamic_seeded_verifier_rejects_missing_reordered_or_crossed_stage_owners() {
    let syntax = crate::parser::parse(DYNAMIC).unwrap();
    let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let ir = checked.execution_ir();
    assert!(lower::actions(ir).is_none());
    let mut image = lower::actions_with_seeded_choices(ir).expect("two exact reducer paths");
    verify::module_with_seeded_choices(ir, &image).unwrap();
    assert!(verify::module(ir, &image).is_err());
    let (index, plan, alternate) = image
        .sites
        .iter()
        .enumerate()
        .find_map(|(index, site)| match site.callee {
            Callee::Seeded(plan) => Some((index, plan, plan.alternate?)),
            _ => None,
        })
        .unwrap();
    assert_ne!(plan.first.prefix.function, alternate.prefix.function);
    assert_ne!(plan.first.element.function, alternate.element.function);
    for forged in [
        SeededPlan {
            alternate: None,
            ..plan
        },
        SeededPlan {
            first: alternate,
            alternate: Some(plan.first),
            ..plan
        },
        SeededPlan {
            alternate: Some(plan.first),
            ..plan
        },
        SeededPlan {
            first: SeededPath {
                element: alternate.element,
                ..plan.first
            },
            alternate: Some(SeededPath {
                element: plan.first.element,
                ..alternate
            }),
            ..plan
        },
        SeededPlan {
            alternate: Some(SeededPath {
                prefix: SeededTarget {
                    bound: alternate.prefix.bound + 1,
                    ..alternate.prefix
                },
                ..alternate
            }),
            ..plan
        },
    ] {
        image.sites[index].callee = Callee::Seeded(forged);
        assert!(
            verify::module_with_seeded_choices(ir, &image).is_err(),
            "accepted {forged:?}"
        );
    }
}

#[test]
fn dynamic_seeded_uses_generic_demand_for_unpaired_reducers() {
    let ambiguous = r#"advance(acc:z):z -> z :=
    ? (= acc 9z) (\item -> + acc item) (\item -> - acc item)

"#;
    let original = "select_path(forward:b):z -> z -> z := ? forward &advance &retreat";
    let third = r#"third(acc:z):z -> z := \item -> + acc item

select_path(forward:b):z -> z -> z := ? forward &advance (? forward &retreat &third)"#;
    for source in [
        format!(
            "{ambiguous}{}",
            &DYNAMIC[DYNAMIC.find("retreat(").unwrap()..]
        ),
        DYNAMIC.replace(original, third),
    ] {
        let syntax = crate::parser::parse(&source).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let program = ir.program();
        let captura = captura::CapturaBindings::new(program, true);
        let sites: Vec<_> = (0..program.arena.len())
            .filter_map(|i| super::super::SeededSite::admit(ir, ExprId(i)))
            .collect();
        assert_eq!(sites.len(), 2);
        for site in sites {
            // This fixture remains valid HIR and its strict sequence contract
            // still holds. The refusal is the specific missing paired proof.
            assert!(captura
                .seeded_plan(program, site, true, |flow| {
                    Some(SeededTarget {
                        function: FunctionId(u32::try_from(flow.body.0).ok()?),
                        bound: flow.bound,
                        shaped: false,
                        returns_shape: false,
                    })
                })
                .is_none());
        }
        let image = lower::actions_with_seeded_choices(ir).expect("owned generic demand");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        assert_eq!(
            image
                .sites
                .iter()
                .filter(|call| matches!(call.callee, Callee::StructuralFold(_)))
                .count(),
            2
        );
        assert!(!image
            .sites
            .iter()
            .any(|call| matches!(call.callee, Callee::Seeded(_))));
    }
}
