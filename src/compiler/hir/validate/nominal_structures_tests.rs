use crate::{
    diagnostic::Category,
    hir::{self, ContextMethod, CoreOp, ExprKind, Target},
    hir_eval, parser,
    semantic::{self, Mode, Policy},
    types::{Prim, Type},
};

const SOURCE: &str = r#"
box[~a] ::
    | boxed ~a

mapbox(f: ~a -> ~b, x: box[~a]): box[~b] := ?= x =>
    boxed value : boxed (@ f value)

foldbox(f: ~b -> ~a -> ~b, seed: ~b, x: box[~a]): ~b := ?= x =>
    boxed value : @ (@ f seed) value

visitbox(f: ~a -> ~m[~b], x: box[~a]): ~m[box[~b]] | traversal ~m := ?= x =>
    boxed value : @: &boxed (@ f value)

functor box ::
    map := &mapbox

foldable box ::
    fold := &foldbox

traversable box ::
    traverse := &visitbox

present(x: z): ?z := ?1 x
folded : z := /: &+ 1z (boxed 4z)
visited : ?(box[z]) := @>/ &present (boxed 4z)
collected : ?(box[z]) := @// (boxed (?1 5z))

! =>
    ! print "printed only after independent admission"
"#;

fn rejected(program: &hir::HirProgram, message: &str) {
    let error = hir::validate(program).unwrap_err();
    assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
    assert!(error.message.contains(message), "{error}");
    let mut stdout = Vec::new();
    assert!(hir_eval::run_with_output(program, &mut stdout).is_err());
    assert!(stdout.is_empty());
}

#[test]
fn forged_nominal_fold_shape_and_witness_are_rejected_before_execution() {
    let parsed = parser::parse_with_syntax(SOURCE, parser::SyntaxPolicy::Canonical).unwrap();
    let ready = semantic::prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
    let valid = ready.hir().unwrap();
    hir::validate(valid).unwrap();

    let mut wrong_result = valid.clone();
    let fold = wrong_result
        .arena
        .iter_mut()
        .find(|node| matches!(node.kind, ExprKind::Call(Target::Builtin(CoreOp::Fold), _)))
        .unwrap();
    fold.ty = Type::Prim(Prim::S);
    rejected(
        &wrong_result,
        "invalid checked nominal structural signature",
    );

    let mut missing_fold = valid.clone();
    missing_fold
        .contextual_methods
        .retain(|(_, role), _| *role != ContextMethod::Fold);
    rejected(
        &missing_fold,
        "invalid checked nominal structural signature",
    );

    let mut wrong_method = valid.clone();
    let map = *wrong_method
        .contextual_methods
        .iter()
        .find(|((_, role), _)| *role == ContextMethod::Map)
        .unwrap()
        .1;
    let traverse = wrong_method
        .contextual_methods
        .iter_mut()
        .find(|((_, role), _)| *role == ContextMethod::Traverse)
        .unwrap()
        .1;
    *traverse = map;
    rejected(&wrong_method, "invalid checked nominal contextual method");
}
