//! Independent HIR admission must re-check the checked constructor substitution.
use super::hir_validation::checked;
use flux_lang::{
    diagnostic::Category,
    hir::{self, ExprKind, Target},
    hir_eval,
    types::{Prim, Type},
};

#[test]
fn constructor_instances_reject_mismatched_heads_in_direct_and_reference_types() {
    let program = checked(
        r#"
keep(x: ~m[~a]): ~m[~a] := x
out := keep (?1 7z)
reference : ?z -> ?z := &keep
!^ =>
    ! print "before application"
    ! print out
"#,
    );
    for direct in [true, false] {
        let mut altered = program.clone();
        let node = altered
            .arena
            .iter_mut()
            .find(|node| match &node.kind {
                ExprKind::Call(Target::Symbol(_), _) => direct,
                ExprKind::Reference(Target::Symbol(_)) => !direct,
                _ => false,
            })
            .expect("checked constructor-polymorphic use");
        let output = Type::Seq(Box::new(Type::Prim(Prim::Z)));
        let application = Type::Fun(
            Box::new(Type::Optional(Box::new(Type::Prim(Prim::Z)))),
            Box::new(output.clone()),
        );
        if direct {
            node.ty = output;
            node.callee_type = Some(application);
        } else {
            node.ty = application;
        }
        let error = hir::validate(&altered).unwrap_err();
        assert_eq!(error.structured().unwrap().category, Category::InvalidHir);

        // A raw HIR program must fail before a host effect, not after forcing
        // the bad instance with already-visible output.
        let mut stdout = Vec::new();
        hir_eval::run_with_output(&altered, &mut stdout).unwrap_err();
        assert!(stdout.is_empty());
    }
}
