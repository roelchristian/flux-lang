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

#[test]
fn instance_heads_must_be_a_checked_nominal_or_a_lexical_constructor() {
    let program =
        checked("keep(x: ~m[~a]): ~m[~a] := x\nwrapped : ((?z -> ?z), z) := (&keep, 0z)\n");
    for (actual, detail) in [
        (
            Type::ApplyCtor(987_654_321, Box::new(Type::Prim(Prim::Z))),
            "unowned abstract constructor",
        ),
        (
            Type::Applied(
                flux_lang::types::NominalId {
                    id: 987_654_321,
                    name: "missing".into(),
                },
                vec![Type::Prim(Prim::Z)],
            ),
            "unknown unary nominal constructor",
        ),
    ] {
        let mut altered = program.clone();
        let node = altered
            .arena
            .iter_mut()
            .find(|node| matches!(node.kind, ExprKind::Reference(Target::Symbol(_))))
            .unwrap();
        node.ty = Type::Fun(Box::new(actual.clone()), Box::new(actual));
        let error = hir::validate(&altered).unwrap_err();
        assert!(error.message.contains(detail), "{error:?}");
        assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
    }
}

#[test]
fn consistent_concrete_head_cannot_forge_its_binding_type() {
    let mut program = checked("keep(x: ~m[~a]): ~m[~a] := x\nreference : ?z -> ?z := &keep\n");
    let node = program
        .arena
        .iter_mut()
        .find(|node| matches!(node.kind, ExprKind::Reference(Target::Symbol(_))))
        .unwrap();
    let sequence = Type::Seq(Box::new(Type::Prim(Prim::Z)));
    node.ty = Type::Fun(Box::new(sequence.clone()), Box::new(sequence));
    let error = hir::validate(&program).unwrap_err();
    assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
}

#[test]
fn nominal_constructor_argument_kind_is_independently_admitted() {
    let program = checked(
        r#"
wrapper[~f/1, ~a] ::
    value : ~f[~a]
wrap(x: ~f[~a]): wrapper[~f, ~a] := wrapper =>
    value := x
original : wrapper[?_, z] := wrap (?1 5z)
! =>
    ! print "must not run"
"#,
    );
    for slot in [0, 1] {
        let mut altered = program.clone();
        let node = altered
            .arena
            .iter_mut()
            .find(|node| {
                matches!(&node.ty, Type::Applied(owner, args)
                if owner.name == "wrapper" && args.len() == 2 &&
                    matches!(args[0], Type::Constructor(_)))
                    && matches!(node.kind, ExprKind::Call(Target::Symbol(_), _))
            })
            .unwrap();
        let Type::Applied(_, args) = &mut node.ty else {
            unreachable!()
        };
        if slot == 0 {
            args[0] = Type::Prim(Prim::Z);
        } else {
            args[1] = args[0].clone();
        }
        let error = hir::validate(&altered).unwrap_err();
        assert!(
            error
                .message
                .contains("invalid HIR unary constructor argument kind"),
            "{error:?}"
        );
        assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
        let mut stdout = Vec::new();
        hir_eval::run_with_output(&altered, &mut stdout).unwrap_err();
        assert!(stdout.is_empty());
    }
}

#[test]
fn raw_nominal_constructor_cannot_apply_an_ordinary_parameter_as_a_head() {
    let mut program = checked("old_box[~a] ::\n    | held_old ~a\n");
    let ctor = program
        .constructors
        .values_mut()
        .find(|ctor| ctor.name.as_ref() == "held_old")
        .unwrap();
    let Type::Var(id) = ctor.payload[0] else {
        unreachable!()
    };
    ctor.payload[0] = Type::ApplyCtor(id, Box::new(Type::Prim(Prim::Z)));
    let error = hir::validate(&program).unwrap_err();
    assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
    assert!(
        error
            .message
            .contains("variant uses the wrong parameter kind"),
        "{error:?}"
    );
}

#[test]
fn a_nominal_taking_a_head_cannot_become_a_unary_value_constructor() {
    let mut program = checked(
        r#"
slot[~f/1] ::
    value : ~f[z]
stored : slot[?_] := slot =>
    value := ?1 5z
keep(x: ~m[~a]): ~m[~a] := x
reference : ?z -> ?z := &keep
! =>
    ! print "must not run"
"#,
    );
    let slot_type = program
        .arena
        .iter()
        .find_map(|node| {
            matches!(&node.ty, Type::Applied(owner, _) if owner.name == "slot")
                .then(|| node.ty.clone())
        })
        .unwrap();
    let node = program
        .arena
        .iter_mut()
        .find(|node| matches!(node.kind, ExprKind::Reference(Target::Symbol(_))))
        .unwrap();
    node.ty = Type::Fun(Box::new(slot_type.clone()), Box::new(slot_type));
    let error = hir::validate(&program).unwrap_err();
    assert!(
        error.message.contains("constructor-polymorphic definition"),
        "{error:?}"
    );
    let mut stdout = Vec::new();
    hir_eval::run_with_output(&program, &mut stdout).unwrap_err();
    assert!(stdout.is_empty());
}

#[test]
fn raw_kinded_variant_payload_must_match_the_selected_head() {
    use flux_lang::types::ConstructorHead;
    let program = checked(
        r#"
carrier[~f/1, ~a] ::
    | held ~f[~a]
a : carrier[?_, z] := held (?1 5z)
wrap : ?z -> carrier[?_, z] := &held
! =>
    ! print "must not run"
"#,
    );
    for direct in [true, false] {
        let mut altered = program.clone();
        let node = altered
            .arena
            .iter_mut()
            .find(|node| match node.kind {
                ExprKind::Call(Target::Constructor(_), _) => direct,
                ExprKind::Reference(Target::Constructor(_)) => !direct,
                _ => false,
            })
            .unwrap();
        let mut output = &mut node.ty;
        if let Type::Fun(_, tail) = output {
            output = tail;
        }
        let Type::Applied(_, args) = output else {
            unreachable!()
        };
        args[0] = Type::Constructor(Box::new(ConstructorHead::Seq));
        let error = hir::validate(&altered).unwrap_err();
        assert!(
            error
                .message
                .contains("variant payload does not match its kinded nominal instance"),
            "{error:?}"
        );
        let mut stdout = Vec::new();
        hir_eval::run_with_output(&altered, &mut stdout).unwrap_err();
        assert!(stdout.is_empty());
    }
}

#[test]
fn kinded_functor_cannot_change_its_fixed_head_in_admitted_hir() {
    use flux_lang::types::ConstructorHead;
    let program = checked(
        r#"
tag[~m/1, ~a] ::
    | tagged ~m[z] ~a
map_tag(f: ~a -> ~b, x: tag[~m, ~a]): tag[~m, ~b] := ?= x =>
    tagged meta item : tagged meta (@ f item)
functor tag[2] ::
    map := &map_tag
inc(x: z): z := + x 1z
x : tag[?_, z] := tagged (?1 7z) 4z
y := @: &inc x
! =>
    ! print "must not run"
"#,
    );
    let mut changed_call = program.clone();
    let node = changed_call
        .arena
        .iter_mut()
        .find(|node| matches!(&node.kind, ExprKind::Call(Target::NominalContext(..), _)))
        .unwrap();
    let Type::Applied(_, args) = &mut node.ty else {
        unreachable!()
    };
    args[0] = Type::Constructor(Box::new(ConstructorHead::Seq));
    let error = hir::validate(&changed_call).unwrap_err();
    assert!(
        error
            .message
            .contains("invalid nominal Functor map instance"),
        "{error:?}"
    );
    let mut stdout = Vec::new();
    hir_eval::run_with_output(&changed_call, &mut stdout).unwrap_err();
    assert!(stdout.is_empty());

    let mut specialized_method = program;
    let method = specialized_method
        .groups
        .iter_mut()
        .flatten()
        .find(|def| def.formals.len() == 2)
        .unwrap();
    let Type::Fun(_, rest) = &mut method.scheme.ty else {
        unreachable!()
    };
    let Type::Fun(_, result) = rest.as_mut() else {
        unreachable!()
    };
    let Type::Applied(_, args) = result.as_mut() else {
        unreachable!()
    };
    args[0] = Type::Constructor(Box::new(ConstructorHead::Optional));
    let failure = hir::validate(&specialized_method).unwrap_err();
    assert_eq!(failure.structured().unwrap().category, Category::InvalidHir);
    hir_eval::run_with_output(&specialized_method, &mut stdout).unwrap_err();
    assert!(stdout.is_empty());
}

#[test]
fn kinded_conditional_functor_rechecks_both_concrete_application_and_abstract_evidence() {
    let template = r#"
wrap[~m/1, ~a] ::
    | tucked ~m[~a]
map_wrapped(f: ~a -> ~b, x: wrap[~m, ~a]): wrap[~m, ~b] | functor ~m := ?= x =>
    tucked item : tucked (@: f item)
functor wrap[2] ::
    map := &map_wrapped
lift(f: ~a -> ~b, x: ~g[~a]): ~g[~b] | functor ~g := @: f x
guard(f: ~a -> ~b, x: wrap[~m, ~a]): wrap[~m, ~b] | functor ~m := BODY
inc(x: z): z := + x 1z
x : wrap[?_, z] := tucked (?1 2z)
y := guard &inc x
! =>
    ! print "must not run"
"#;
    for call in ["@: f x", "lift f x"] {
        let mut program = checked(&template.replace("BODY", call));
        let node = program
            .groups
            .iter_mut()
            .flatten()
            .find(|def| {
                def.formals.len() == 2
                    && matches!(
                        &program.arena[def.body.0].kind,
                        ExprKind::Call(Target::NominalContext(..) | Target::Symbol(_), _)
                    )
            })
            .unwrap();
        assert_eq!(node.scheme.constraints.len(), 1);
        node.scheme.constraints.clear();
        let error = hir::validate(&program).unwrap_err();
        assert!(error.message.contains("lacks functor"), "{error:?}");
        let mut stdout = Vec::new();
        hir_eval::run_with_output(&program, &mut stdout).unwrap_err();
        assert!(stdout.is_empty());
    }
}

#[test]
fn kinded_conditional_functor_rejects_forged_reference_on_an_unauthorized_fixed_head() {
    use flux_lang::types::ConstructorHead;
    let mut program = checked(
        r#"
wrap[~m/1, ~a] ::
    | tucked ~m[~a]
map_wrapped(f: ~a -> ~b, x: wrap[~m, ~a]): wrap[~m, ~b] | functor ~m := ?= x =>
    tucked item : tucked (@: f item)
functor wrap[2] ::
    map := &map_wrapped
unmapped[~a] ::
    | hold ~a
blocked := tucked (hold 2z)
ref : (z -> z) -> wrap[?_, z] -> wrap[?_, z] := &@:
! =>
    ! print "must not run"
"#,
    );
    let unauthorized = program
        .arena
        .iter()
        .find_map(|node| match &node.ty {
            Type::Applied(owner, args) if owner.name == "wrap" => match args.first() {
                Some(Type::Constructor(head))
                    if matches!(head.as_ref(), ConstructorHead::Named(id) if id.name == "unmapped") =>
                {
                    Some(node.ty.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    let node = program
        .arena
        .iter_mut()
        .find(|node| matches!(node.kind, ExprKind::Reference(Target::NominalContext(..))))
        .unwrap();
    let Type::Fun(_, rest) = &mut node.ty else {
        unreachable!()
    };
    let Type::Fun(input, output) = rest.as_mut() else {
        unreachable!()
    };
    **input = unauthorized.clone();
    **output = unauthorized;
    let error = hir::validate(&program).unwrap_err();
    assert!(
        error.message.contains("does not satisfy functor"),
        "{error:?}"
    );
    let mut stdout = Vec::new();
    hir_eval::run_with_output(&program, &mut stdout).unwrap_err();
    assert!(stdout.is_empty());
}

#[test]
fn conditional_nominal_bind_rechecks_role_premises_and_declarations_before_execution() {
    use flux_lang::{hir::ContextMethod, types::Class};
    for body in ["@>> f x", "use_monad f x", "@ (reference f) x"] {
        let source = r#"
box[~m/1, ~a] ::
    | boxed ~m[~a]

get(x: box[~m, ~a]): ~m[~a] := ?= x =>
    boxed item : item

map_box(f: ~a -> ~b, x: box[~m, ~a]): box[~m, ~b] | functor ~m :=
    boxed (@: f (get x))
pure_box(x: ~a): box[~m, ~a] | applicative ~m := boxed (@1 x)
ap_box(f: box[~m, ~a -> ~b], x: box[~m, ~a]): box[~m, ~b] | applicative ~m :=
    boxed (@:: (get f) (get x))
bind_box(f: ~a -> box[~m, ~b], x: box[~m, ~a]): box[~m, ~b] | monad ~m :=
    boxed (@>> (\ item -> get (@ f item)) (get x))

instance box[2] ::
    @: := map_box
    @1 := pure_box
    @:: := ap_box
    @>> := bind_box

use_monad(f: ~a -> ~m[~b], x: ~m[~a]): ~m[~b] | monad ~m := @>> f x
reference(f: ~a -> box[~m, ~b]): box[~m, ~a] -> box[~m, ~b] | monad ~m := @ &@>> f
guard(f: ~a -> box[~m, ~b], x: box[~m, ~a]): box[~m, ~b] | monad ~m :=
    BODY

next(x: z): box[?_, z] := @1 (+ x 1z)
x : box[?_, z] := boxed (?1 2z)
y := guard &next x
!^ =>
    ! print "must not run"
"#;
        let original = checked(&source.replace("BODY", body));
        let mut altered = original.clone();
        let guard = altered
            .groups
            .iter_mut()
            .flatten()
            .find(|def| {
                def.formals.len() == 2
                    && def
                        .scheme
                        .constraints
                        .first()
                        .is_some_and(|c| c.class == Class::Monad)
                    && altered.arena[def.body.0].span.start > source.find("guard(").unwrap_or(0)
            })
            .expect("checked nominal caller");
        guard.scheme.constraints.clear();
        let failure = hir::validate(&altered).unwrap_err();
        assert_eq!(failure.structured().unwrap().category, Category::InvalidHir);
        let expected = if body == "use_monad f x" {
            "lacks functor"
        } else {
            "lacks monad"
        };
        assert!(failure.message.contains(expected), "{failure:?}");
        let mut stdout = Vec::new();
        hir_eval::run_with_output(&altered, &mut stdout).unwrap_err();
        assert!(stdout.is_empty());

        let mut altered = original;
        let method = altered
            .arena
            .iter()
            .find_map(|node| match node.kind {
                ExprKind::Reference(Target::NominalContext(ContextMethod::Bind, method)) => {
                    Some(method)
                }
                _ => None,
            })
            .expect("checked bind reference");
        let def = altered
            .groups
            .iter_mut()
            .flatten()
            .find(|def| def.symbol == method)
            .unwrap();
        def.scheme.constraints.clear();
        let failure = hir::validate(&altered).unwrap_err();
        assert_eq!(failure.structured().unwrap().category, Category::InvalidHir);
        hir_eval::run_with_output(&altered, &mut stdout).unwrap_err();
        assert!(stdout.is_empty());
    }
}
