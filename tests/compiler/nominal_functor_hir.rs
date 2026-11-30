use flux_lang::{
    diagnostic::Category,
    hir::{self, ExprKind, Target},
    hir_eval, parser,
    semantic::{self, Mode, Policy},
    types::{Prim, Type},
};

fn reject(program: &hir::HirProgram, detail: &str) {
    let failure = hir::validate(program).unwrap_err();
    assert_eq!(failure.structured().unwrap().category, Category::InvalidHir);
    assert!(failure.message.contains(detail), "{failure}");
    let mut sink = Vec::new();
    hir_eval::run_with_output(program, &mut sink).unwrap_err();
    assert!(sink.is_empty());
}

#[test]
fn nominal_functor_metadata_is_independently_admitted() {
    let source = r#"
left[~a] ::
    | first ~a

right[~a] ::
    | second ~a

left_map(f: ~a -> ~b, x: left[~a]): left[~b] := ?= x =>
    first v : first (assist (@ f v))

assist(x: ~a): ~a := x

right_map(f: ~a -> ~b, x: right[~a]): right[~b] := ?= x =>
    second v : second (@ f v)

functor left ::
    map := &left_map

functor right ::
    map := &right_map

root : z := 99z
inc(x: z): z := + x 1z
a : left[z] := @: &inc (first 1z)
b : right[z] := @: &inc (second 2z)
as_value : (z -> z) -> left[z] -> left[z] := &@:

!^ =>
    ! print "printed only after independent admission"
"#;

    let parsed = parser::parse_with_syntax(source, parser::SyntaxPolicy::Canonical).unwrap();
    let ready = semantic::prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
    let valid = ready.hir().unwrap();
    hir::validate(valid).unwrap();
    let targets: Vec<_> = valid
        .arena
        .iter()
        .enumerate()
        .filter_map(|(i, n)| match n.kind {
            ExprKind::Call(Target::NominalContext(hir::ContextMethod::Map, method), _) => {
                Some((i, method))
            }
            _ => None,
        })
        .collect();
    assert_eq!(targets.len(), 2);
    assert_ne!(targets[0].1, targets[1].1);

    let mut forged = valid.clone();
    let first = &mut forged.arena[targets[0].0].kind;
    let ExprKind::Call(Target::NominalContext(hir::ContextMethod::Map, method), _) = first else {
        unreachable!()
    };
    *method = targets[1].1;
    reject(&forged, "nominal Functor map instance");

    let mut forged = valid.clone();
    let ExprKind::Call(target, _) = &mut forged.arena[targets[0].0].kind else {
        unreachable!()
    };
    *target = Target::Builtin(hir::CoreOp::Map);
    reject(&forged, "cannot use native collection fallback");

    let mut forged = valid.clone();
    let node = forged
        .arena
        .iter_mut()
        .find(|n| {
            matches!(
                n.kind,
                ExprKind::Reference(Target::NominalContext(hir::ContextMethod::Map, _))
            )
        })
        .unwrap();
    let Type::Fun(_, tail) = &mut node.ty else {
        unreachable!()
    };
    let Type::Fun(_, output) = tail.as_mut() else {
        unreachable!()
    };
    **output = Type::Optional(Box::new(Type::Prim(Prim::Z)));
    reject(&forged, "nominal Functor map instance");

    let mut forged = valid.clone();
    let method = forged
        .groups
        .iter()
        .flatten()
        .find(|d| d.symbol == targets[0].1)
        .unwrap();
    let body = method.body.0;
    let root = forged
        .groups
        .iter()
        .flatten()
        .find(|d| d.formals.is_empty() && matches!(forged.node(d.body).kind, ExprKind::Literal(_)))
        .unwrap()
        .symbol;
    let load = forged.arena[..=body]
        .iter_mut()
        .rev()
        .find(|n| matches!(n.kind, ExprKind::Load(_)))
        .unwrap();
    load.kind = ExprKind::Load(root);
    reject(&forged, "cannot capture another root binding");

    // Validation already accepted this clone's cached plan before the edit.
    // The mutated transitive helper must be rechecked, not trusted from cache.
    let mut forged = valid.clone();
    let helper = forged
        .groups
        .iter()
        .flatten()
        .find(|d| d.formals.len() == 1 && matches!(forged.node(d.body).kind, ExprKind::Load(_)))
        .unwrap()
        .body;
    forged.arena[helper.0].kind = ExprKind::Load(root);
    reject(&forged, "cannot capture another root binding");
}

#[test]
fn nominal_apply_cannot_forge_a_map_identity_at_the_same_arity() {
    let source = r#"
box[~a] ::
    | boxed ~a
functor box ::
    map := &mapper
applicative box ::
    pure := &inject
    apply := &apply_box
mapper(f: ~a -> ~b, x: box[~a]): box[~b] := ?= x =>
    boxed item : boxed (@ f item)
inject(x: ~a): box[~a] := boxed x
apply_box(f: box[~a -> ~b], x: box[~a]): box[~b] := ?= f =>
    boxed callback : ?= x =>
        boxed item : boxed (@ callback item)
inc(x:z):z := + x 1z
mapped := @: &inc (boxed 0z)
applied := @:: (boxed &inc) (boxed 2z)
! =>
    ! print "printed only after independent admission"
"#;
    let parsed = parser::parse_with_syntax(source, parser::SyntaxPolicy::Canonical).unwrap();
    let ready = semantic::prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
    let mut forged = ready.hir().unwrap().clone();
    let mapper = forged
        .arena
        .iter()
        .find_map(|n| match n.kind {
            ExprKind::Call(Target::NominalContext(hir::ContextMethod::Map, id), _) => Some(id),
            _ => None,
        })
        .unwrap();
    let apply = forged
        .arena
        .iter_mut()
        .find_map(|n| match &mut n.kind {
            ExprKind::Call(Target::NominalContext(hir::ContextMethod::Apply, id), _) => Some(id),
            _ => None,
        })
        .unwrap();
    *apply = mapper;
    reject(&forged, "invalid nominal contextual method instance");
}
