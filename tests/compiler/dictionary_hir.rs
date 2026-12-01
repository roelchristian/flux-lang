use super::hir_validation::checked;
use flux_lang::{
    diagnostic::Category,
    hir::{self, ExprKind},
    hir_eval,
    types::{Prim, Type},
};

#[test]
fn dictionary_hir_requires_homogeneous_pairs_and_an_admissible_key_type() {
    let template = checked("d := #{ 1z : 2z, 3z : 4z }\n!^ =>\n    ! print d");
    let id = template
        .arena
        .iter()
        .position(|n| matches!(n.kind, ExprKind::Dictionary(_)))
        .unwrap();
    for case in 0..5 {
        let mut p = template.clone();
        let ExprKind::Dictionary(entries) = &p.arena[id].kind else {
            unreachable!()
        };
        let entries = entries.clone();
        let bad = Type::Seq(Box::new(Type::Prim(Prim::Z)));
        match case {
            0 => p.arena[entries[0].1 .0].ty = Type::Prim(Prim::S),
            1 => p.arena[entries[1].0 .0].ty = Type::Prim(Prim::S),
            2 => {
                p.arena[id].ty = Type::Dict(Box::new(bad.clone()), Box::new(Type::Prim(Prim::Z)));
                for (key, _) in &entries {
                    p.arena[key.0].ty = bad.clone();
                }
            }
            3 => p.arena[id].ty = Type::Never,
            _ => {
                p.arena[id].kind =
                    ExprKind::Dictionary(vec![(entries[0].0, entries[0].0), entries[1]])
            }
        }
        let mut stdout = Vec::new();
        let err = hir_eval::run_with_output(&p, &mut stdout).unwrap_err();
        assert_eq!(err.structured().unwrap().category, Category::InvalidHir);
        assert!(stdout.is_empty());
        assert!(hir::validate(&p).is_err());
    }
}

#[test]
fn empty_dictionary_hir_cannot_claim_a_sequence_key_even_without_a_sample() {
    let mut p = checked("d:{s:q}:=#{}");
    let node = p
        .arena
        .iter_mut()
        .find(|n| matches!(n.kind, ExprKind::Dictionary(_)))
        .unwrap();
    node.ty = Type::Dict(
        Box::new(Type::Seq(Box::new(Type::Prim(Prim::Z)))),
        Box::new(Type::Prim(Prim::Q)),
    );
    let error = hir::validate(&p).unwrap_err();
    assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
    assert!(error.message.contains("hash"), "{error}");
}
