use flux_lang::{
    diagnostic::Category,
    hir::{self, CoreOp, ExprId, ExprKind, LiftMode, Target},
    hir_eval, parser,
    semantic::{self, Mode},
};

pub(super) fn checked(source: &str) -> hir::HirProgram {
    let program = flux_lang::parser::parse(source).unwrap();
    semantic::prepare(&program, Mode::Script)
        .unwrap()
        .hir()
        .clone()
}

#[test]
fn editing_public_hir_rechecks_the_root_capture_proof() {
    let mut ir = checked(
        r#"bias := 7z
make(x:z):z -> z := \k -> + k bias
!^ =>
    ! print (@ (make 3z) 11z)
"#,
    );
    let mut output = Vec::new();
    hir_eval::run_with_output(&ir, &mut output).unwrap();
    assert_eq!(output, b"18\n");

    // Replace a global load with an in-scope, same-typed local load. The
    // checked HIR stays valid; its old proof of detachment does not.
    let make = ir
        .groups
        .iter()
        .flatten()
        .find(|d| !d.formals.is_empty())
        .unwrap();
    let local = make.formals[0];
    let ExprKind::Closure { body, .. } = ir.node(make.body).kind else {
        panic!("expected the maker to construct a closure");
    };
    let ExprKind::Call(_, args) = &ir.node(body).kind else {
        panic!("expected the closure to add its two operands");
    };
    let read = args[1];
    assert!(matches!(ir.node(read).kind, ExprKind::Load(_)));
    ir.arena[read.0].kind = ExprKind::Load(local);
    output.clear();
    hir_eval::run_with_output(&ir, &mut output).unwrap();
    assert_eq!(output, b"14\n");
}

#[test]
fn escaped_blocks_read_the_formal_of_the_call_that_created_them() {
    let ir = checked(
        r#"make(x:z):!z := ! =>
    x
make_nested(x:z):!z :=
    local(y:z):!z := ! =>
        + x y
    local 2z
direct := make 9z
nested := make_nested 40z
!^ =>
    ! print (! direct, ! nested)
"#,
    );
    let mut output = Vec::new();
    hir_eval::run_with_output(&ir, &mut output).unwrap();
    assert_eq!(output, b"(9, 42)\n");
}

#[test]
fn malformed_public_hir_fails_before_any_output() {
    let mut p = checked("! =>\n    (^= ! print \"not emitted\" =>\n        _ : ()\n    )");
    let entry = p.entry.unwrap();
    p.arena[entry.0].kind = ExprKind::Tuple(vec![entry]);
    let mut sink = Vec::new();
    let err = hir_eval::run_with_output(&p, &mut sink).unwrap_err();
    assert_eq!(err.structured().unwrap().category, Category::InvalidHir);
    assert!(err.message.contains("expression reference"));
    assert!(sink.is_empty());
    assert!(hir_eval::view_entry(&p).is_err());
}

#[test]
fn invalid_lift_and_wrong_builtin_arity_are_distinct() {
    let p = checked("x := + [1z 2z] 3z");
    let i = p
        .arena
        .iter()
        .position(|n| matches!(&n.kind, ExprKind::Call(Target::Builtin(CoreOp::Add), _)))
        .unwrap();
    let mut no_witness = p.clone();
    no_witness.arena[i].evidence = None;
    assert!(hir::validate(&no_witness)
        .unwrap_err()
        .message
        .contains("arithmetic witness"));
    let mut bad_plan = p.clone();
    bad_plan.arena[i].lift_mode = Some(LiftMode::Scalar);
    assert!(hir::validate(&bad_plan)
        .unwrap_err()
        .message
        .contains("lifting evidence"));
    let mut bad_arity = p;
    let ExprKind::Call(_, args) = &mut bad_arity.arena[i].kind else {
        unreachable!()
    };
    args.pop();
    assert!(hir::validate(&bad_arity)
        .unwrap_err()
        .message
        .contains("expects 2"));
}

#[test]
fn missing_entry_or_call_child_is_not_an_index_panic() {
    let mut p = checked("! =>\n    ()");
    p.entry = Some(ExprId(usize::MAX));
    let err = hir_eval::run(&p).unwrap_err();
    assert_eq!(err.structured().unwrap().category, Category::InvalidHir);
}

#[test]
fn generic_valid_hir_preserves_each_checked_application() {
    let src = r#"
id(x:~a):~a := x
both := (id 8n,id "well")
square := (& =>
    @* * . .
)
! =>
    (^= ! print (both,@ square 3q) =>
        _ : ()
    )
"#;
    let p = checked(src);
    hir::validate(&p).expect("generic HIR with polymorphic and tacit applications");
    assert_eq!(hir_eval::run(&p).unwrap().stdout, "((8, well), 9)\n");
}

#[test]
fn rejects_cross_closure_load_and_missing_concrete_schema() {
    let p = checked("aa(x:z):z := x\nbb(y:z):z := y\npair := (aa 1z,bb 2z)");
    let loads = p
        .arena
        .iter()
        .enumerate()
        .filter_map(|(i, node)| {
            if let ExprKind::Load(id) = node.kind {
                Some((i, id))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(loads.len(), 2);
    let mut malformed = p;
    malformed.arena[loads[1].0].kind = ExprKind::Load(loads[0].1);
    assert!(hir::validate(&malformed)
        .unwrap_err()
        .message
        .contains("lexical owner"));

    let mut missing = checked("row :: { key:z }\nt:#row := #[]");
    let table = missing
        .arena
        .iter_mut()
        .find(|n| n.table_schema.is_some())
        .unwrap();
    table.table_schema = None;
    assert!(hir::validate(&missing)
        .unwrap_err()
        .message
        .contains("table layout"));
}

#[test]
fn escapes_cannot_skip_the_nearest_boundary_or_cross_an_action() {
    for body in [
        r#"inner:()^ioerr := (^ =>
            ^: missing "inner"
        )
        ^? inner"#,
        r#"inner:!(()^ioerr) := (! =>
            (^ =>
                ^: missing "inner"
            )
        )
        ^? ! inner"#,
    ] {
        let mut p = checked(&format!(
            "! =>\n    (^ =>\n        {body}\n        ()\n    )"
        ));
        let outer = p
            .arena
            .iter()
            .filter_map(|n| match n.kind {
                ExprKind::Fallible { boundary, .. } => Some(boundary),
                _ => None,
            })
            .last()
            .unwrap();
        let raised = p
            .arena
            .iter_mut()
            .find(|n| matches!(n.kind, ExprKind::Raise { .. }))
            .unwrap();
        let ExprKind::Raise { boundary, .. } = &mut raised.kind else {
            unreachable!()
        };
        assert_ne!(*boundary, outer);
        *boundary = outer;
        assert!(hir::validate(&p)
            .unwrap_err()
            .message
            .contains("nearest lexical"));
    }
}

#[test]
fn named_call_target_is_checked_before_any_effects() {
    let p = checked(
        r#"data := 7z
f(x:z):z := x
g(x,y:z):z := + x y
! =>
    (^ =>
        ^? ! print "not emitted"
        ^? ! print f 3z
        ()
    )"#,
    );
    let value = p
        .groups
        .iter()
        .flatten()
        .find(|d| d.formals.is_empty())
        .unwrap()
        .symbol;
    let dyadic = p
        .groups
        .iter()
        .flatten()
        .find(|d| d.formals.len() == 2)
        .unwrap()
        .symbol;
    for (replacement, reason) in [(value, "value binding"), (dyadic, "expects 2 operand")] {
        let mut malformed = p.clone();
        let call = malformed
            .arena
            .iter_mut()
            .find_map(|node| match &mut node.kind {
                ExprKind::Call(Target::Symbol(id), _) => Some(id),
                _ => None,
            })
            .unwrap();
        *call = replacement;
        let mut sink = Vec::new();
        let failure = hir_eval::run_with_output(&malformed, &mut sink).unwrap_err();
        assert!(failure.message.contains(reason), "{failure}");
        assert!(sink.is_empty());
    }
}

#[test]
fn admits_contextual_result_witnesses_not_inconsistent_public_hir() {
    use flux_lang::types::{Prim, Type};
    let program = checked(
        r#"
<< "res"
src:z^s := ^1 3z
step(x:z):z^s := ^1 x
out:z^s := res.bind &step src
identity(x:z):z := x
mapped:z^s := @: &identity out
collected := res.collect [src out]
mapper:(z->z)->(z^s)->(z^s) := &@:
check := ^+ mapped
"#,
    );
    let invalid = |op, reference: bool| {
        let mut copy = program.clone();
        let item = copy
            .arena
            .iter_mut()
            .find(|node| match node.kind {
                ExprKind::Call(Target::Builtin(target), _) => !reference && target == op,
                ExprKind::Reference(Target::Builtin(target)) => reference && target == op,
                _ => false,
            })
            .unwrap();
        if reference {
            let Type::Fun(_, body) = &mut item.ty else {
                unreachable!()
            };
            let Type::Fun(_, result) = body.as_mut() else {
                unreachable!()
            };
            **result = Type::Result(Box::new(Type::Prim(Prim::Z)), Box::new(Type::Prim(Prim::B)));
        } else {
            item.ty = Type::Prim(Prim::N);
        }
        let error = hir::validate(&copy).unwrap_err();
        assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
        assert!(
            error.message.contains("contextual operation disagrees"),
            "{error}"
        );
    };
    for op in [
        CoreOp::ResultSuccess,
        CoreOp::ResBind,
        CoreOp::ResCollect,
        CoreOp::Map,
        CoreOp::ResOk,
    ] {
        invalid(op, false);
    }
    invalid(CoreOp::Map, true);
}

#[test]
fn sequence_neighborhood_admission_rechecks_direct_and_reference_result_types() {
    use flux_lang::types::{Prim, Type};

    let source = r#"
src := [1z 2z 4z]
prefix := @[ &+/ src
suffix := @] &+/ src
blocks := @][ 2n &+/ src
pref : ([z] -> z) -> [z] -> [z] := &@[
suff : ([z] -> z) -> [z] -> [z] := &@]
block : n -> ([z] -> z) -> [z] -> [z] := &@][
"#;
    let parsed = parser::parse(source).unwrap();
    let prepared = semantic::prepare(&parsed, Mode::Script).unwrap();
    let valid = prepared.hir();
    for op in [
        CoreOp::PrefixWindowMap,
        CoreOp::SuffixWindowMap,
        CoreOp::SequenceBlockMap,
    ] {
        for reference in [false, true] {
            let mut forged = valid.clone();
            let node = forged
                .arena
                .iter_mut()
                .find(|node| match node.kind {
                    ExprKind::Call(Target::Builtin(target), _) => !reference && target == op,
                    ExprKind::Reference(Target::Builtin(target)) => reference && target == op,
                    _ => false,
                })
                .expect("checked neighborhood identity");
            let mut result = &mut node.ty;
            while let Type::Fun(_, next) = result {
                result = next;
            }
            *result = Type::Seq(Box::new(Type::Prim(Prim::B)));
            let error = hir::validate(&forged).unwrap_err();
            assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
            assert!(
                error.message.contains("contextual operation disagrees"),
                "{op:?} (reference={reference}): {error}"
            );
        }
    }
}

#[test]
fn composed_action_witness_keeps_the_nested_result_error_type_fixed() {
    use flux_lang::types::{Prim, Type};

    let source = r#"
<< "act"
out : (z -> z) -> !(z^s) -> !(z^s) := &act.map_result
"#;
    let mut program = checked(source);
    let node = program
        .arena
        .iter_mut()
        .find(|node| {
            matches!(
                node.kind,
                ExprKind::Reference(Target::Builtin(CoreOp::ActionMapResult))
            )
        })
        .expect("qualified fallible map identity");
    let Type::Fun(_, tail) = &mut node.ty else {
        panic!("contextual callback operand");
    };
    let Type::Fun(_, output) = tail.as_mut() else {
        panic!("contextual source operand");
    };
    let Type::Action(result) = output.as_mut() else {
        panic!("suspended contextual output");
    };
    let Type::Result(_, error) = result.as_mut() else {
        panic!("typed failure context");
    };
    **error = Type::Prim(Prim::Z);
    let error = hir::validate(&program).unwrap_err();
    assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
    assert!(
        error.message.contains("contextual operation disagrees"),
        "{error}"
    );
}

#[test]
fn forged_ordering_callback_is_rejected_before_output() {
    let program = checked(
        r#"<< "arr"
good(x:z):z := x
bad(x:z):b := > x 0z
bad_callback := &bad
!^ =>
    ! print "not emitted"
    ! print (>: &good [2z 1z])
    ! print (arr.grade &good [2z 1z])
"#,
    );
    let bad_callback = ExprId(
        program
            .arena
            .iter()
            .position(|node| node.ty.to_string() == "z->b")
            .expect("fixture includes a Boolean-returning callback"),
    );
    for op in [CoreOp::SortAsc, CoreOp::ArrayGrade] {
        let mut forged = program.clone();
        let args = forged
            .arena
            .iter_mut()
            .find_map(|node| match &mut node.kind {
                ExprKind::Call(Target::Builtin(target), args) if *target == op => Some(args),
                _ => None,
            })
            .expect("fixture exercises the checked ordering primitive");
        args[0] = bad_callback;
        let mut sink = Vec::new();
        let failure = hir_eval::run_with_output(&forged, &mut sink).unwrap_err();
        assert_eq!(failure.structured().unwrap().category, Category::InvalidHir);
        assert!(sink.is_empty());
    }
}

#[test]
fn editing_public_hir_refreshes_the_admitted_free_binding_set() {
    let mut ir = checked(
        r#"make(x:z,y:z):z -> z := \k -> + k x
!^ =>
    ! print (@ (make 3z 5z) 11z)
"#,
    );
    let make = ir
        .groups
        .iter()
        .flatten()
        .find(|d| d.formals.len() == 2)
        .unwrap();
    let replacement = make.formals[1];
    let ExprKind::Closure { body, .. } = ir.node(make.body).kind else {
        panic!("expected a closure");
    };
    let ExprKind::Call(_, args) = &ir.node(body).kind else {
        panic!("expected two operands");
    };
    let read = args[1];
    let mut output = Vec::new();
    hir_eval::run_with_output(&ir, &mut output).unwrap();
    assert_eq!(output, b"14\n");
    ir.arena[read.0].kind = ExprKind::Load(replacement);
    output.clear();
    hir_eval::run_with_output(&ir, &mut output).unwrap();
    assert_eq!(output, b"16\n");
}
