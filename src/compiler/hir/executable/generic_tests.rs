use super::*;
use crate::{
    parser,
    semantic::{prepare, Mode},
    ExecutionBackend, FsInput, RuntimeOptions,
};

const SOURCE: &str = r#"
id(x:~a):~a := x
pair(x:~a,y:~a):(~a,~a) := (x,y)
again(x:~b):~b := id x
pass(f:~a -> ~a,x:~a):~a := @ f x
factory(bias:z):z -> z := \x -> + x bias
make(x:z):!z := ! =>
    x
stages(x:n):n -> n -> n := \y -> \z -> + (+ x y) z
staged(x:~a):n := @@ &stages (3n,4n,5n)
!^ =>
    ! print (id 7z)
    ! print (id .{second := 2z, first := 1z})
    kept := id (factory 7z)
    ! print (@ kept 5z)
    delayed := id (make 9z)
    ! print (! delayed)
    ! print (pair 3z 4z)
    ! print (again 13z)
    ! print (pass &id 23z)
    ! print (staged 0z)
"#;

#[test]
fn generic_vm_instances_preserve_aggregate_callable_and_action_lifetimes() {
    compare_instances(
        SOURCE,
        b"7\n{second := 2; first := 1}\n12\n9\n(3, 4)\n13\n23\n12\n",
    );
}

#[test]
fn generic_record_instances_preserve_reordered_rows_across_call_forms() {
    compare_instances(
        r#"
row(x:.{first:~a,second:~a}):.{first:~a,second:~a} := x
prefixed(seed:z,x:.{first:~a,second:~a}):.{first:~a,second:~a} := x
keep(f:~a -> ~a):~a -> ~a := f
made(x:~a):.{first:~a,second:~a} := .{second := x,first := x}
!^ =>
    ! print (row .{second := 2z,first := 1z})
    ! print (@ &row .{second := 4z,first := 3z})
    ! print (@ (keep &row) .{second := 6z,first := 5z})
    part := @ &prefixed 7z
    ! print (@ part .{second := 8z,first := 7z})
    ! print (made 9z)
    ! print (@ &made 10z)
"#,
        b"{second := 2; first := 1}\n{second := 4; first := 3}\n{second := 6; first := 5}\n{second := 8; first := 7}\n{second := 9; first := 9}\n{second := 10; first := 10}\n",
    );
}

#[test]
fn open_record_instances_preserve_residual_rows_across_call_forms() {
    compare_instances(
        r#"
get(row:.{x:z, | ~r}):z := .x row
forward(row:.{x:z, | ~r}):z := get row
keep(row:.{x:z, | ~r}):.{x:z, | ~r} := row
prefixed(seed:z,row:.{x:z, | ~r}):z := + seed (.x row)
!^ =>
    ! print (get .{other := "left", x := 7z})
    ! print (forward .{x := 9z, extra := 0z})
    ! print (keep .{other := "preserved", x := 11z})
    ! print (@ &get .{other := 1z, x := 13z})
    part := @ &prefixed 2z
    ! print (@ part .{extra := "right", x := 15z})
"#,
        b"7\n9\n{other := preserved; x := 11}\n13\n17\n",
    );
}

#[test]
fn open_record_fields_preserve_ordinary_and_residual_type_evidence() {
    compare_instances(
        r#"
get(row:.{value:~a, | ~r}):~a := .value row
forward(row:.{value:~a, flag:b, | ~r}):~a := get row
keep(row:.{value:~a, | ~r}):.{value:~a, | ~r} := row
!^ =>
    ! print (get .{extra := "left", value := 7z})
    ! print (forward .{value := "payload", flag := 1b, spare := 0z})
    ! print (@ &get .{extra := 9z, value := ?1 11z})
    ! print (keep .{extra := "retained", value := [2z 3z]})
    ! print (@: &get [.{value := 4z, flag := 0b} .{value := 6z, flag := 1b}])
"#,
        b"7\npayload\n?1 11\n{extra := retained; value := [2 3]}\n[4 6]\n",
    );
}

#[test]
fn sequence_projection_preserves_authored_record_orders_and_quantified_fields() {
    compare_instances(
        r#"
open(rows:[.{value:~a, | ~r}]):[~a] := .value rows
closed(rows:[.{value:s,flag:b}]):[s] := .value rows
keep(rows:[.{value:~a, | ~r}]):[.{value:~a, | ~r}] := rows
!^ =>
    ! print (open [.{flag := 0b, value := "a"} .{value := "b", flag := 1b}])
    ! print (closed [.{flag := 0b, value := "c"} .{value := "d", flag := 1b}])
    ! print (@ &open [.{flag := 0b, value := ?1 7z} .{value := ?0, flag := 1b}])
    ! print (keep [.{flag := 0b, value := "left"} .{value := "right", flag := 1b}])
"#,
        b"[a b]\n[c d]\n[?1 7 ?0]\n[{flag := 0b; value := left} {value := right; flag := 1b}]\n",
    );
}

#[test]
fn open_record_projection_requires_its_fixed_field_and_type() {
    let field_type = Type::Var(1);
    let row = Type::Record(crate::types::Row {
        fields: vec![("value".into(), field_type.clone())],
        tail: Some(2),
    });
    assert_eq!(
        structural_projection(None, &row, "value", &field_type, true),
        Some(u8::MAX)
    );
    assert_eq!(
        structural_projection(None, &row, "value", &field_type, false),
        None
    );
    assert_eq!(
        structural_projection(None, &row, "other", &field_type, true),
        None
    );
    assert_eq!(
        structural_projection(None, &row, "value", &Type::Var(3), true),
        None
    );
}

#[test]
fn open_record_signature_requires_fixed_fields_and_consistent_residuals() {
    let parsed = parser::parse("get(row:.{x:z, | ~r}):z := .x row").unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let source = prepared.hir();
    let fixed = Type::Prim(Prim::Z);
    let extra = Type::Prim(Prim::S);
    let row = |fields, tail| Type::Record(crate::types::Row { fields, tail });
    let open = row(vec![("x".into(), fixed.clone())], Some(1));
    let pattern = Type::Tuple(vec![open.clone(), open]);
    let first = row(
        vec![("extra".into(), extra.clone()), ("x".into(), fixed.clone())],
        None,
    );
    let reordered = row(
        vec![("x".into(), fixed.clone()), ("extra".into(), extra.clone())],
        None,
    );
    let accepts = |second: Type| {
        signature_instance_in(
            Some(source),
            &pattern,
            &Type::Tuple(vec![first.clone(), second]),
        )
    };
    assert!(accepts(reordered));
    assert!(!accepts(row(vec![("extra".into(), extra.clone())], None)));
    assert!(!accepts(row(vec![("x".into(), extra)], None)));
    assert!(!accepts(row(vec![("x".into(), fixed)], None)));
}

#[test]
fn checked_numeric_instances_preserve_scalar_call_forms() {
    compare_instances(
        r#"
twice(x:~a):~a | num ~a := + x x
again(x:~a):~a | num ~a := twice x
product(x:~a,y:~a):~a | exact ~a := * x y
!^ =>
    ! print (twice 7z)
    ! print (again 3n)
    ! print (@ &twice 1.5r)
    multiply := @ &product 4z
    ! print (@ multiply 3z)
    ! print (product 2n 5n)
    ! print (twice (/ 3q 4q))
    ! print (product 1.5d 2.5d)
"#,
        b"14\n6\n3\n12\n10\n3/2\n3.75\n",
    );
}

#[test]
fn numeric_callable_instances_reject_forged_specializations() {
    let parsed =
        parser::parse("twice(x:~a):~a | num ~a := + x x\n!^ =>\n    ! print (twice 7z)\n").unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let mut source = prepared.hir().clone();
    let symbol = source
        .groups
        .iter()
        .flatten()
        .find(|def| scalar_evidence::definition(def))
        .unwrap()
        .symbol;
    let call = source
        .arena
        .iter_mut()
        .find(|node| matches!(node.kind, ExprKind::Call(Target::Symbol(id), _) if id == symbol))
        .unwrap();
    let string = Type::Prim(Prim::S);
    call.callee_type = Some(Type::Fun(Box::new(string.clone()), Box::new(string)));
    assert!(super::super::validate::scalar_callable_instances(&source).is_err());
}

#[test]
fn checked_numeric_operators_preserve_authored_domains() {
    compare_instances(
        r#"
difference(x:~a,y:~a):~a | num ~a := - x y
magnitude(x:~a):~a | num ~a := | x
power(x:~a,y:n):~a | num ~a := ** x y
ratio(x:~a,y:~b):q | exact ~a, exact ~b := / x y
!^ =>
    ! print (difference 12n 5n)
    ! print (@ &magnitude (-: 3z))
    ! print (power 2r 3n)
    ! print (ratio 3z 4n)
    ! print (ratio 1.5d 2q)
"#,
        b"7\n3\n8\n3/4\n3/4\n",
    );
}

#[test]
fn constrained_closures_use_their_bound_and_inherited_numeric_instances() {
    compare_instances(
        r#"
twice(x:~a):~a | num ~a := @ (\y -> + y y) x
square := &(* . .)
!^ =>
    ! print (@ square 4z, @ square 2.5d, twice 3r)
"#,
        b"(16, 6.25, 6)\n",
    );
}

#[test]
fn checked_exact_division_preserves_the_first_fault_and_effect_prefix() {
    let parsed = parser::parse(
        "ratio(x:~a,y:~b):q | exact ~a, exact ~b := / x y\n!^ =>\n    ! print \"before\"\n    ! print (ratio 1.5d 0n)\n    ! print \"after\"\n",
    ).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend| {
            let mut output = Vec::new();
            let result = backend.during(|| {
                prepared.run_with_host_options(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut output,
                    RuntimeOptions {
                        optimize,
                        ..RuntimeOptions::default()
                    },
                )
            });
            let error = result.unwrap_err();
            assert!(error.message.contains("division by zero"), "{error}");
            assert_eq!(output, b"before\n");
            (error, output)
        };
        assert_eq!(run(ExecutionBackend::Vm), run(ExecutionBackend::Hir));
    }
}

#[test]
fn constrained_operators_reject_forged_operand_and_class_evidence() {
    let parsed = parser::parse(
        "power(x:~a,y:n):~a | num ~a := ** x y\nratio(x:~a,y:~b):q | exact ~a, exact ~b := / x y\n",
    )
    .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let source = prepared.hir();
    let scopes = evidence_scope::EvidenceScopes::derive(
        source,
        &captura::CapturaBindings::new(source, true),
    )
    .unwrap();
    for (group, defs) in source.groups.iter().enumerate() {
        for (slot, def) in defs.iter().enumerate() {
            let node = source.node(def.body);
            let ExprKind::Call(Target::Builtin(op), operands) = &node.kind else {
                continue;
            };
            assert!(scalar_evidence::scalar_call(
                source, def.body, node, &scopes
            ));
            let mut forged = source.clone();
            match op {
                CoreOp::Pow => forged.arena[operands[1].0].ty = Type::Prim(Prim::Z),
                CoreOp::Div => {
                    forged.groups[group][slot].scheme.constraints[0].class =
                        crate::types::Class::Num;
                }
                _ => unreachable!(),
            }
            assert!(!scalar_evidence::scalar_call(
                &forged,
                def.body,
                forged.node(def.body),
                &evidence_scope::EvidenceScopes::derive(
                    &forged,
                    &captura::CapturaBindings::new(&forged, true),
                )
                .unwrap(),
            ));
        }
    }
}

#[test]
fn checked_comparison_instances_preserve_structural_equality_and_ordering() {
    compare_instances(
        r#"
same(x:~a,y:~a):b | eq ~a := == x y
earlier(x:~a,y:~a):b | ord ~a := < x y
!^ =>
    ! print (same 7z 7z)
    ! print (same [1z 2z] [1z 3z])
    ! print (@@ &same (.{a := 1z,b := "x"}, .{b := "x",a := 1z}))
    ! print (earlier "left" "right")
    ! print (earlier 1.5d 1.48d)
    ! print (earlier 9223372036854775808z 9223372036854775809z)
"#,
        b"1b\n0b\n1b\n1b\n0b\n1b\n",
    );
}

#[test]
fn constrained_equality_owns_original_operators_across_startup_and_calls() {
    compare_instances(
        r#"
same(x:~a,y:~a):b | eq ~a := = x y
different(x:~a,y:~a):b | eq ~a := /= x y
saved := same 9223372036854775808z 9223372036854775808z
!^ =>
    ! print saved
    ! print (same -0r 0r, different "left" "right")
    ! print (@@ &same ([1z 2z], [1z 3z]))
    partial := @ &different .{a := 1z,b := "same"}
    ! print (@ partial .{b := "same",a := 1z})
"#,
        b"1b\n(1b, 1b)\n0b\n0b\n",
    );
}

#[test]
fn constrained_equality_requires_the_source_operator_and_lexical_class() {
    let parsed = parser::parse("same(x:~a,y:~a):b | eq ~a := = x y").unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let source = prepared.hir();
    let body = source.groups[0][0].body;
    let check = |program: &HirProgram| {
        let bindings = captura::CapturaBindings::new(program, true);
        let scopes = evidence_scope::EvidenceScopes::derive(program, &bindings).unwrap();
        scalar_evidence::scalar_call(program, body, program.node(body), &scopes)
    };
    assert!(check(source));
    let mut forged = source.clone();
    forged.arena[body.0].evidence = Some(crate::core::operation::Operation::Builtin("/=".into()));
    assert!(!check(&forged));
    let mut forged = source.clone();
    forged.groups[0][0].scheme.constraints.clear();
    assert!(!check(&forged));
}

#[test]
fn ordering_callable_instances_reject_forged_boolean_specialization() {
    let parsed = parser::parse(
        "earlier(x:~a,y:~a):b | ord ~a := < x y\n!^ =>\n    ! print (earlier 2z 3z)\n",
    )
    .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let mut source = prepared.hir().clone();
    let symbol = source
        .groups
        .iter()
        .flatten()
        .find(|def| scalar_evidence::definition(def))
        .unwrap()
        .symbol;
    let call = source
        .arena
        .iter_mut()
        .find(|node| matches!(node.kind, ExprKind::Call(Target::Symbol(id), _) if id == symbol))
        .unwrap();
    let boolean = Type::Prim(Prim::B);
    call.callee_type = Some(Type::Fun(
        Box::new(boolean.clone()),
        Box::new(Type::Fun(Box::new(boolean.clone()), Box::new(boolean))),
    ));
    assert!(super::super::validate::scalar_callable_instances(&source).is_err());
}

#[test]
fn open_row_replacement_preserves_generic_fields_and_residual_order() {
    compare_instances(
        r#"
<< rec
direct(row:.{value:z, | ~r}):.{value:z, | ~r} := rec.set (rec.path &.value) 5z row
set(row:.{value:~a, | ~r},next:~a):.{value:~a, | ~r} := .={value := next} row
!^ =>
    ! print (direct .{flag := 0b, value := 2z})
    ! print (set .{flag := 1b, value := 7z, note := "kept"} 19z)
    ! print (@@ &set (.{value := ["old"], spare := ?1 6z}, ["new" "value"]))
"#,
        b"{flag := 0b; value := 5}\n{flag := 1b; value := 19; note := kept}\n{value := [new value]; spare := ?1 6}\n",
    );
}

#[test]
fn open_table_projection_uses_checked_fields_from_each_layout() {
    compare_instances(
        r#"
values(rows:#.{value:~a, | ~r}):[~a] := .value rows
first := #: .{flag := [0b 1b], value := ["a" "b"]}
second := #: .{value := [7z 9z], extra := [0z 1z]}
!^ =>
    ! print (values first)
    ! print (@ &values second)
"#,
        b"[a b]\n[7 9]\n",
    );
}

#[test]
fn open_row_replacement_requires_the_fixed_field_and_residual_type() {
    let parsed =
        parser::parse("set(row:.{value:z, | ~r}):.{value:z, | ~r} := .={value := 19z} row")
            .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let source = prepared.hir();
    let site = |op| {
        let index = source.arena.iter().position(|node| {
            matches!(node.kind, ExprKind::Call(Target::Builtin(found), _) if found == op)
        }).unwrap();
        ExprId(index)
    };
    let path = site(CoreOp::RecPath);
    let set = site(CoreOp::RecSet);
    let admit = |source: &HirProgram, id, open_rows| {
        super::super::NativeKernelSite::admit_record_lens(
            ExecutionIr::from_prepared(source),
            id,
            open_rows,
        )
        .is_some()
    };
    assert!(admit(source, path, true));
    assert!(admit(source, set, true));
    assert!(!admit(source, path, false));
    let mut forged = source.clone();
    let ExprKind::Call(_, args) = &source.node(path).kind else {
        unreachable!()
    };
    forged.arena[args[0].0].kind = ExprKind::Reference(Target::Projection("missing".into()));
    assert!(!admit(&forged, path, true));
    let Type::Record(row) = &mut forged.arena[set.0].ty else {
        unreachable!()
    };
    row.tail = Some(u32::MAX);
    assert!(!admit(&forged, set, true));
}

#[test]
fn open_record_lens_reads_preserve_generic_fields_and_optional_absence() {
    compare_instances(
        r#"
<< rec
get(row:.{value:~a, | ~r}):~a := rec.get (rec.path &.value) row
peek(row:?.{value:~a, | ~r}):?~a := rec.preview (rec.path &.value) row
!^ =>
    ! print (get .{flag := 1b, value := "kept"})
    ! print (peek (?1 .{value := 7z, spare := 1b}))
    missing:?.{value:z, flag:b} := ?0
    ! print (@ &peek missing)
"#,
        b"kept\n?1 7\n?0\n",
    );
}

#[test]
fn checked_lens_preview_rejects_a_nonoptional_result() {
    let parsed = parser::parse(
        "<< rec\npeek(row:?.{value:z, | ~r}):?z := rec.preview (rec.path &.value) row",
    )
    .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let mut source = prepared.hir().clone();
    let index = source
        .arena
        .iter()
        .position(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::RecPreview), _)
            )
        })
        .unwrap();
    let site = ExprId(index);
    let admit = |source: &HirProgram, strict| {
        super::super::NativeKernelSite::admit_record_lens(
            ExecutionIr::from_prepared(source),
            site,
            strict,
        )
        .is_some()
    };
    assert!(admit(&source, true));
    assert!(!admit(&source, false));
    source.arena[index].ty = Type::Prim(Prim::Z);
    assert!(!admit(&source, true));
}

#[test]
fn removing_open_record_fields_preserves_the_residual_row() {
    compare_instances(
        r#"
<< rec
drop_value(row:.{value:~a, keep:z, | ~r}):.{keep:z, | ~r} := rec.drop &.value row
forward(row:.{keep:z, value:~a, | ~r}):.{keep:z, | ~r} := drop_value row
!^ =>
    ! print (drop_value .{note := "preserved", value := 7z, keep := 23z})
    ! print (forward .{keep := 13z, value := [1z 2z], note := ?1 8z})
    ! print (@ &drop_value .{keep := 5z, value := "gone"})
"#,
        b"{note := preserved; keep := 23}\n{keep := 13; note := ?1 8}\n{keep := 5}\n",
    );
}

#[test]
fn open_row_removal_rejects_unwitnessed_exclusions_and_changed_residuals() {
    let parsed = parser::parse(
        "<< rec\ndrop_value(row:.{value:z, keep:z, | ~r}):.{keep:z, | ~r} := rec.drop &.value row",
    )
    .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let source = prepared.hir();
    let def = source
        .groups
        .iter()
        .flatten()
        .find(|def| !def.formals.is_empty())
        .unwrap();
    assert!(structural_row_contract(def));

    let mut forged = def.clone();
    forged
        .scheme
        .row_lacks
        .values_mut()
        .next()
        .unwrap()
        .insert("missing".into());
    assert!(!structural_row_contract(&forged));
    let mut forged = def.clone();
    let Type::Fun(input, _) = &mut forged.scheme.ty else {
        unreachable!()
    };
    **input = Type::Seq(input.clone());
    assert!(!structural_row_contract(&forged));

    let admit = |source: &HirProgram| {
        super::super::NativeKernelSite::admit_record_lens(
            ExecutionIr::from_prepared(source),
            def.body,
            true,
        )
        .is_some()
    };
    assert!(admit(source));
    let mut forged = source.clone();
    let Type::Record(row) = &mut forged.arena[def.body.0].ty else {
        unreachable!()
    };
    row.tail = Some(u32::MAX);
    assert!(!admit(&forged));
}

#[test]
fn record_merge_preserves_order_and_work() {
    compare_instances(
        r#"
<< rec
merged := rec.merge .{ x := 1z } .{ z := 3z, y := 2z }
keep(row) := rec.merge row .{}
keep_right(row) := rec.merge .{} row
!^ =>
    ! print merged
    ! print (keep .{ b := 2z, a := 1z })
    ! print (keep_right .{ y := "text", x := 1b })
"#,
        b"{x := 1; z := 3; y := 2}\n{b := 2; a := 1}\n{y := text; x := 1b}\n",
    );
}

#[test]
fn record_merge_requires_disjoint_fields_and_a_checked_residual() {
    let parsed = parser::parse(
        "<< rec\nmerge(row) := rec.merge row .{}\nprefix(row) := rec.merge .{ x := 1z } row",
    )
    .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let source = prepared.hir();
    let mut calls = source
        .arena
        .iter()
        .enumerate()
        .filter_map(|(position, node)| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::RecMerge), _)
            )
            .then_some(ExprId(position))
        });
    let keep = calls.next().unwrap();
    let prefix = calls.next().unwrap();
    assert!(calls.next().is_none());
    let admit = |source: &HirProgram, id, strict| {
        super::super::NativeKernelSite::admit_record_merge(
            ExecutionIr::from_prepared(source),
            id,
            strict,
        )
        .is_some()
    };
    assert!(admit(source, keep, true));
    assert!(!admit(source, keep, false));
    assert!(!admit(source, prefix, true));

    let mut forged = source.clone();
    let Type::Record(row) = &mut forged.arena[keep.0].ty else {
        unreachable!()
    };
    row.tail = Some(u32::MAX);
    assert!(!admit(&forged, keep, true));
}

#[test]
fn record_merge_prefix_preserves_the_right_residual() {
    compare_instances(
        r#"
<< rec
prefix(row) := rec.merge .{ name := "site", code := 7z } row
!^ =>
    ! print (prefix .{ y := 2z, x := 1z })
    ! print (@ &prefix .{ extra := ?1 "text" })
    ! print (prefix .{})
"#,
        b"{name := site; code := 7; y := 2; x := 1}\n{name := site; code := 7; extra := ?1 text}\n{name := site; code := 7}\n",
    );
}

#[test]
fn record_merge_prefix_proof_rejects_forged_exclusions_or_formal() {
    let parsed = parser::parse("<< rec\nprefix(row) := rec.merge .{ label := 1z } row").unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let source = prepared.hir();
    let def = source.groups.iter().flatten().next().unwrap();
    let admit = |def| {
        super::super::NativeKernelSite::admit_record_prefix(ExecutionIr::from_prepared(source), def)
            .is_some()
    };
    assert!(admit(def));
    let mut forged = def.clone();
    forged.scheme.row_lacks.clear();
    assert!(!admit(&forged));
    let mut forged = def.clone();
    forged.formals[0] = def.symbol;
    assert!(!admit(&forged));
}

#[test]
fn table_select_preserves_prefix_schema_and_callback_work() {
    compare_instances(
        r#"
<< rec
<< df
prefix(row) := rec.merge .{ label := "site" } row
project(row:.{y:z,x:z}):.{copy:z} := .{ copy := .x row }
empty:#.{y:z,x:z} := #[]
rows:#.{y:z,x:z} := #[.{y := 2z, x := 1z} .{y := 4z, x := 3z}]
!^ =>
    ! print (df.schema (df.select &prefix empty))
    ! print (df.select &prefix rows)
    ! print (df.select &project rows)
"#,
        b"[(label, s) (y, z) (x, z)]\n#[{label := site; y := 2; x := 1} {label := site; y := 4; x := 3}]\n#[{copy := 1} {copy := 3}]\n",
    );
}

#[test]
fn table_dropna_keeps_original_rows_order_and_empty_schema() {
    compare_instances(
        r#"
<< df
pick(row:.{x:?z,id:z}):?z := .x row
rows:#.{x:?z,id:z} := #[.{x := ?1 4z, id := 2z} .{x := ?0, id := 1z} .{x := ?1 2z, id := 3z}]
missing:#.{x:?z,id:z} := #[.{x := ?0, id := 1z}]
empty:#.{x:?z,id:z} := #[]
!^ =>
    ! print (df.dropna &pick rows)
    ! print (df.dropna &.x missing)
    ! print (df.schema (df.dropna &.x empty))
"#,
        b"#[{x := ?1 4; id := 2} {x := ?1 2; id := 3}]\n#[]\n[(x, ?z) (id, z)]\n",
    );
}

#[test]
fn eager_row_callbacks_own_complete_startup() {
    let script = r#"
<< df
pick(row:.{id:z,x:?z}):?z := .x row
keep(rows:#.{id:z,x:?z}):#.{id:z,x:?z} := df.dropna &pick rows
unique(rows:#.{id:z,x:?z}):#.{id:z,x:?z} := =.[.id] rows
project(row:.{id:z,x:?z}):.{copy:z} := .{copy := .id row}
select(rows:#.{id:z,x:?z}):#.{copy:z} := df.select &project rows
rows:#.{id:z,x:?z} := #[.{id := 1z, x := ?0} .{id := 2z, x := ?1 9z} .{id := 2z, x := ?1 8z}]
empty:#.{id:z,x:?z} := #[]
kept := keep rows
first := unique kept
selected := select first
empty_selection := select (unique (keep empty))
!^ =>
    ! print first
    ! print selected
    ! print (df.schema empty_selection)
"#;
    let parsed = parser::parse(script).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let image = ExecutableModule::admit_complete_startup(prepared.execution_ir())
        .unwrap()
        .expect("eager row callbacks must have a complete startup image");
    assert!(image.sites.iter().any(|site| matches!(
        site.callee,
        Callee::Filter(site) if site.mode == super::filter_site::FilterMode::DropNa
    )));
    assert!(image
        .sites
        .iter()
        .any(|site| matches!(site.callee, Callee::DistinctBy(_))));
    assert!(image
        .sites
        .iter()
        .any(|site| matches!(site.callee, Callee::TableSelect(_))));
    compare_instances(
        script,
        b"#[{id := 2; x := ?1 9}]\n#[{copy := 2}]\n[(copy, z)]\n",
    );
}

#[test]
fn optional_sequences_keep_order_payloads_and_work() {
    compare_instances(
        r#"
<< df
fill(default:~a,items:[?~a]):[~a] := df.fill default items
present(items:[?~a]):[~a] := df.present items
ready := df.fill 9z [?1 2z ?0 ?1 3z]
empty:[?z] := []
!^ =>
    ! print ready
    ! print (present [?0 ?1 "kept" ?0])
    ! print (fill .{x := 9z, y := 8z} [?1 .{y := 2z, x := 1z} ?0])
    ! print (df.fill 4z empty, df.present empty)
"#,
        b"[2 9 3]\n[kept]\n[{y := 2; x := 1} {x := 9; y := 8}]\n([], [])\n",
    );
}

#[test]
fn optional_sequence_leaf_rejects_mismatched_types_and_forged_operation() {
    let syntax = parser::parse(
        "<< df\n!^ =>\n    ! print (df.fill 9z [?1 2z ?0])\n    ! print (df.present [?1 2z ?0])",
    )
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let admit = |source: &HirProgram, origin| {
        super::super::NativeKernelSite::admit_leaf(ExecutionIr::from_prepared(source), origin)
    };
    for operation in [CoreOp::Fill, CoreOp::PresentOnly] {
        let (origin, args) = source
            .arena
            .iter()
            .enumerate()
            .find_map(|(index, node)| match &node.kind {
                ExprKind::Call(Target::Builtin(op), args) if *op == operation => {
                    Some((ExprId(index), args))
                }
                _ => None,
            })
            .unwrap();
        assert!(admit(source, origin).is_some());

        let mut forged = source.clone();
        forged.arena[origin.0].ty = Type::Seq(Box::new(Type::Prim(Prim::S)));
        assert!(admit(&forged, origin).is_none());

        let mut forged = source.clone();
        forged.arena[args.last().unwrap().0].ty = Type::Seq(Box::new(Type::Prim(Prim::Z)));
        assert!(admit(&forged, origin).is_none());

        let mut forged = source.clone();
        forged.arena[origin.0].evidence = None;
        assert!(admit(&forged, origin).is_none());

        if operation == CoreOp::Fill {
            let mut forged = source.clone();
            forged.arena[args[0].0].ty = Type::Prim(Prim::S);
            assert!(admit(&forged, origin).is_none());
        }
    }
}

#[test]
fn table_describe_preserves_empty_columns_means_and_work() {
    compare_instances(
        r#"
<< df
rows:#.{amount:?z,label:s} := #[.{amount := ?1 2z, label := "left"} .{amount := ?0, label := "right"} .{amount := ?1 5z, label := "last"}]
empty:#.{amount:?z,label:s} := #[]
pos:#(r,?s) := #[(1.0r, ?1 "a") (5.0r, ?0)]
summary := df.describe rows
describe(table:#.{amount:?~a,label:s}) := df.describe table
!^ =>
    ! print summary
    ! print (describe empty)
    ! print (df.describe pos)
"#,
        b"#[{column := amount; type := ?z; rows := 3; missing := 1; mean := ?1 7/2} {column := label; type := s; rows := 3; missing := 0; mean := ?0}]\n\
#[{column := amount; type := ?z; rows := 0; missing := 0; mean := ?0} {column := label; type := s; rows := 0; missing := 0; mean := ?0}]\n\
#[{column := 1; type := r; rows := 2; missing := 0; mean := ?1 3} {column := 2; type := ?s; rows := 2; missing := 1; mean := ?0}]\n",
    );
}

#[test]
fn first_class_table_inspectors_specialize_startup_templates() {
    compare_instances(
        r#"
<< df
schema_of := &df.schema
describe := &df.describe
rows := #[.{amount := ?1 2z,label := "left"} .{amount := ?0,label := "right"} .{amount := ?1 5z,label := "last"}]
summary := @ describe rows
empty:#.{note:?s} := #[]
!^ =>
    ! print summary
    ! print (@ schema_of rows)
    ! print (@ describe empty)
    ! print (@: schema_of [#[(1z, "a")] #[(3z, "b")]])
"#,
        b"#[{column := amount; type := ?z; rows := 3; missing := 1; mean := ?1 7/2} {column := label; type := s; rows := 3; missing := 0; mean := ?0}]\n\
[(amount, ?z) (label, s)]\n\
#[{column := note; type := ?s; rows := 0; missing := 0; mean := ?0}]\n\
[[(1, z) (2, s)] [(1, z) (2, s)]]\n",
    );
}

#[test]
fn first_class_table_inspectors_recheck_exact_results_and_schema() {
    let syntax = parser::parse("<< df\ninspect := &df.schema\ndescribe := &df.describe\n").unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let admits = |operation, signature: &Type, layout: Option<&crate::hir::TableSchema>| {
        NativeCallableContract::admit_reference(Some(source), operation, signature, layout, true)
            == Some(NativeCallableContract::ValueTransport)
    };
    let mut references = 0;
    for node in &source.arena {
        let ExprKind::Reference(Target::Builtin(
            operation @ (CoreOp::TableDescribeInfo | CoreOp::TableSchemaInfo),
        )) = node.kind
        else {
            continue;
        };
        references += 1;
        let layout = node.table_schema.as_deref();
        assert!(admits(operation, &node.ty, layout));
        let Type::Fun(input, _) = &node.ty else {
            panic!("expected a unary table inspector");
        };
        let wrong = Type::Fun(input.clone(), Box::new(Type::Prim(Prim::N)));
        assert!(!admits(operation, &wrong, layout));
        let foreign = crate::hir::TableSchema::Positional(vec![Type::Prim(Prim::S)]);
        assert!(!admits(operation, &node.ty, Some(&foreign)));
        if operation == CoreOp::TableDescribeInfo {
            assert!(!admits(operation, &node.ty, None));
        }
    }
    assert_eq!(references, 2);
}

#[test]
fn table_describe_rejects_a_forged_result_or_schema() {
    let syntax =
        parser::parse("<< df\n!^ =>\n    ! print (df.describe #[.{amount := ?1 2z}])").unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let admit = |source: &HirProgram, origin| {
        super::super::NativeKernelSite::admit_leaf(ExecutionIr::from_prepared(source), origin)
    };
    let origin = source
        .arena
        .iter()
        .enumerate()
        .find_map(|(index, node)| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::TableDescribeInfo), _)
            )
            .then_some(ExprId(index))
        })
        .unwrap();
    assert!(admit(source, origin).is_some());

    let mut forged = source.clone();
    let Some(layout) = &mut forged.arena[origin.0].table_schema else {
        unreachable!()
    };
    let crate::hir::TableSchema::Named(fields) = std::rc::Rc::make_mut(layout) else {
        unreachable!()
    };
    fields.swap(0, 1);
    assert!(admit(&forged, origin).is_none());

    let mut forged = source.clone();
    let node = &mut forged.arena[origin.0];
    let Type::Table(row) = &mut node.ty else {
        unreachable!()
    };
    let Type::Record(row) = row.as_mut() else {
        unreachable!()
    };
    row.fields
        .iter_mut()
        .find(|(label, _)| label == "mean")
        .unwrap()
        .1 = Type::Prim(Prim::Z);
    let layout = forged.instance_schema(&forged.node(origin).ty);
    forged.arena[origin.0].table_schema = layout;
    assert!(admit(&forged, origin).is_none());
}

#[test]
fn reordered_startup_table_keeps_authored_rows_and_declared_schema() {
    compare_instances(
        r#"
<< df
rows:#.{amount:?z,label:s} := #[.{label := "left", amount := ?1 2z} .{amount := ?0, label := "right"} .{label := "last", amount := ?1 5z}]
summary := df.describe rows
!^ =>
    ! print rows
    ! print (:# rows)
    ! print (df.schema rows)
    ! print summary
"#,
        b"#[{amount := ?1 2; label := left} {amount := ?0; label := right} {amount := ?1 5; label := last}]\n\
[{label := left; amount := ?1 2} {amount := ?0; label := right} {label := last; amount := ?1 5}]\n\
[(amount, ?z) (label, s)]\n\
#[{column := amount; type := ?z; rows := 3; missing := 1; mean := ?1 7/2} {column := label; type := s; rows := 3; missing := 0; mean := ?0}]\n",
    );
}

#[test]
fn generic_table_rows_preserve_schema_across_direct_and_indirect_calls() {
    compare_instances(
        r#"
<< df
describe(table) := df.describe table
forward(table) := describe table
schema(table) := df.schema table
empty:#.{x:?z} := #[]
!^ =>
    ! print (describe #[.{x := 2z} .{x := 4z}])
    ! print (forward empty)
    ! print (@ &describe #[(1z, "a") (3z, "b")])
    ! print (schema #[(1z, "a")])
"#,
        b"#[{column := x; type := z; rows := 2; missing := 0; mean := ?1 3}]\n\
#[{column := x; type := ?z; rows := 0; missing := 0; mean := ?0}]\n\
#[{column := 1; type := z; rows := 2; missing := 0; mean := ?1 2} {column := 2; type := s; rows := 2; missing := 0; mean := ?0}]\n\
[(1, z) (2, s)]\n",
    );
}

#[test]
fn generic_table_row_instances_require_structural_and_consistent_rows() {
    let table = |row| Type::Table(Box::new(row));
    let variable = table(Type::Var(0));
    let signature = Type::Tuple(vec![variable.clone(), variable]);
    assert!(generic_value_template(&signature));

    let row = |fields: &[(&str, Prim)]| {
        table(Type::Record(crate::types::Row {
            fields: fields
                .iter()
                .map(|(name, ty)| ((*name).into(), Type::Prim(*ty)))
                .collect(),
            tail: None,
        }))
    };
    let named = row(&[("x", Prim::Z), ("y", Prim::S)]);
    let reordered = row(&[("y", Prim::S), ("x", Prim::Z)]);
    let positional = table(Type::Tuple(vec![Type::Prim(Prim::Z), Type::Prim(Prim::S)]));
    let forged = table(Type::Prim(Prim::Z));

    assert!(signature_instance(
        &signature,
        &Type::Tuple(vec![named.clone(), reordered])
    ));
    assert!(signature_instance(
        &signature,
        &Type::Tuple(vec![positional.clone(), positional.clone()])
    ));
    assert!(!signature_instance(
        &signature,
        &Type::Tuple(vec![named, positional])
    ));
    assert!(!signature_instance(
        &signature,
        &Type::Tuple(vec![forged.clone(), forged])
    ));
}

#[test]
fn distinct_by_accepts_lexically_constrained_generic_hash_keys() {
    compare_instances(
        r#"
unique(rows:[.{id:~a,label:s}]):[.{id:~a,label:s}] | hash ~a := =.[.id] rows
unique_table(rows:#.{id:~a,label:s}):#.{id:~a,label:s} | hash ~a := =.[.id] rows
!^ =>
    ! print (unique [.{id := 1z, label := "integer"} .{id := 1z, label := "ignored"}])
    ! print (unique [.{id := "id", label := "string"} .{id := "id", label := "ignored"}])
    ! print (@ &unique [.{id := (1z, "id"), label := "pair"} .{id := (1z, "id"), label := "ignored"}])
    ! print (unique_table #[.{id := "x", label := "first"} .{id := "x", label := "ignored"}])
"#,
        b"[{id := 1; label := integer}]\n[{id := id; label := string}]\n[{id := (1, id); label := pair}]\n#[{id := x; label := first}]\n",
    );
}

#[test]
fn hash_callable_instances_reject_eq_only_keys() {
    let parsed = parser::parse(
        "unique(rows:[.{id:~a}]):[.{id:~a}] | hash ~a := =.[.id] rows\n!^ =>\n    ! print (unique [.{id := 1z}])",
    )
    .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let mut source = prepared.hir().clone();
    let def = source
        .groups
        .iter()
        .flatten()
        .find(|def| scalar_evidence::definition(def))
        .unwrap();
    let symbol = def.symbol;
    let group = source
        .groups
        .iter()
        .position(|group| group.iter().any(|def| def.symbol == symbol))
        .unwrap();
    let slot = source.groups[group]
        .iter()
        .position(|def| def.symbol == symbol)
        .unwrap();
    let owner = Origin::Named {
        group: group as u32,
        slot: slot as u32,
    };
    let body = def.body;
    assert!(DistinctBySite::admit(&source, body, Some(owner), None).is_some());
    assert!(DistinctBySite::admit(&source, body, None, None).is_none());

    let node = source
        .arena
        .iter_mut()
        .find(|node| matches!(&node.kind, ExprKind::Call(Target::Symbol(id), _) if *id == symbol))
        .unwrap();
    let rows = Type::Seq(Box::new(Type::Record(crate::types::Row {
        fields: vec![("id".into(), Type::Seq(Box::new(Type::Prim(Prim::Z))))],
        tail: None,
    })));
    node.callee_type = Some(Type::Fun(Box::new(rows.clone()), Box::new(rows)));
    assert!(super::super::validate::scalar_callable_instances(&source).is_err());
}

#[test]
fn relational_sets_reject_forged_schema_and_non_eq_elements() {
    let parsed = parser::parse(
        "<< df\n!^ =>\n    ! print (df.union #[.{a := 1z}] #[.{a := 2z}])\n    ! print (=. [1z 2z])",
    )
    .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let source = prepared.hir();
    let admit = |source: &HirProgram, id| {
        super::super::NativeKernelSite::admit_leaf(ExecutionIr::from_prepared(source), id)
    };
    for (index, node) in source.arena.iter().enumerate() {
        let ExprKind::Call(Target::Builtin(operation), operands) = &node.kind else {
            continue;
        };
        let origin = ExprId(index);
        match operation {
            CoreOp::TableUnion => {
                assert!(admit(source, origin).is_some());
                let mut forged = source.clone();
                forged.arena[origin.0].table_schema = None;
                assert!(admit(&forged, origin).is_none());
                let mut forged = source.clone();
                forged.arena[operands[1].0].ty = Type::Table(Box::new(Type::Tuple(vec![])));
                assert!(admit(&forged, origin).is_none());
            }
            CoreOp::Distinct => {
                assert!(admit(source, origin).is_some());
                let mut forged = source.clone();
                let non_eq = Type::Seq(Box::new(Type::Action(Box::new(Type::Prim(Prim::Unit)))));
                forged.arena[operands[0].0].ty = non_eq.clone();
                forged.arena[origin.0].ty = non_eq;
                assert!(admit(&forged, origin).is_none());
            }
            _ => {}
        }
    }
}

#[test]
fn distinct_by_preserves_stable_rows_and_callback_work() {
    compare_instances(
        r#"
<< df
rows:#.{id:z,label:s} := #[.{id := 1z, label := "first"} .{label := "second", id := 1z} .{id := 2z, label := "third"} .{id := 1z, label := "first"}]
empty:#.{id:z,label:s} := #[]
unique : [.{id:z,label:s}] -> [.{id:z,label:s}] => =.[.id]
!^ =>
    ! print (=.[.id] rows)
    ! print (=.[.id .label] (:# rows))
    ! print (unique (:# rows))
    ! print (df.schema (=.[.id] empty))
"#,
        b"#[{id := 1; label := first} {id := 2; label := third}]\n\
[{id := 1; label := first} {label := second; id := 1} {id := 2; label := third}]\n\
[{id := 1; label := first} {id := 2; label := third}]\n\
[(id, z) (label, s)]\n",
    );
}

#[test]
fn first_class_sequence_distinct_preserves_order_and_lexical_equality() {
    compare_instances(
        r#"
unique(xs:[~a]):[~a] | eq ~a := @ &=. xs
saved := unique [2z 1z 2z 3z 1z]
!^ =>
    ! print saved
    ! print (unique ["first" "first" "last"])
    ! print (unique [.{a := 1z,b := "x"} .{b := "x",a := 1z} .{a := 2z,b := "y"}])
    ! print (@: &=. [[2z 2z 1z] [3z 4z 3z]])
"#,
        b"[2 1 3]\n[first last]\n[{a := 1; b := x} {a := 2; b := y}]\n[[2 1] [3 4]]\n",
    );
}

#[test]
fn first_class_sequence_distinct_rejects_missing_equality_and_mismatched_result() {
    let syntax = parser::parse("unique(xs:[~a]):[~a] | eq ~a := @ &=. xs").unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let body = source.groups[0][0].body;
    let ExprKind::Call(_, operands) = &source.node(body).kind else {
        panic!("expected a native reference application");
    };
    let reference = operands[0];
    let admitted = |source: &HirProgram| {
        let bindings = captura::CapturaBindings::new(source, true);
        let scopes = evidence_scope::EvidenceScopes::derive(source, &bindings).unwrap();
        map_site::leaf_reference(source, reference, true, None, Some((&scopes, body)))
    };
    assert!(admitted(source));
    let mut forged = source.clone();
    forged.groups[0][0].scheme.constraints.clear();
    assert!(!admitted(&forged));
    let mut forged = source.clone();
    let Type::Fun(_, output) = &mut forged.arena[reference.0].ty else {
        panic!("expected a unary reference signature");
    };
    **output = Type::Seq(Box::new(Type::Prim(Prim::B)));
    assert!(!admitted(&forged));
}

#[test]
fn first_class_optional_sequences_reuse_startup_templates_and_partial_calls() {
    compare_instances(
        r#"
<< df
fill_all := &df.fill
trim_all := &df.present
saved := @@ fill_all (6z, [?0 ?1 2z ?0])
!^ =>
    ! print saved
    fill_text := @ fill_all "default"
    ! print (@ fill_text [?1 "first" ?0 ?1 "last"])
    ! print (@ trim_all [?0 ?1 .{a := 1z} ?0])
    ! print (@: trim_all [[?1 2z ?0] [?0 ?1 3z]])
    ! print (@ fill_text [])
"#,
        b"[6 2 6]\n[first default last]\n[{a := 1}]\n[[2] [3]]\n[]\n",
    );
}

#[test]
fn first_class_optional_sequences_require_matching_payloads_and_absent_schema() {
    let payload = Type::Prim(Prim::Z);
    let optional_input = Type::Seq(Box::new(Type::Optional(Box::new(payload.clone()))));
    let output = Type::Seq(Box::new(payload.clone()));
    let trim = Type::Fun(Box::new(optional_input.clone()), Box::new(output.clone()));
    let fill = Type::Fun(Box::new(payload), Box::new(trim.clone()));
    assert_eq!(
        NativeCallableContract::admit(CoreOp::PresentOnly, &trim, false),
        Some(NativeCallableContract::Leaf)
    );
    assert_eq!(
        NativeCallableContract::admit(CoreOp::Fill, &fill, false),
        Some(NativeCallableContract::Leaf)
    );
    let wrong_replacement = Type::Fun(Box::new(Type::Prim(Prim::S)), Box::new(trim.clone()));
    assert!(NativeCallableContract::admit(CoreOp::Fill, &wrong_replacement, false).is_none());
    let wrong_result = Type::Fun(
        Box::new(optional_input),
        Box::new(Type::Seq(Box::new(Type::Prim(Prim::B)))),
    );
    assert!(NativeCallableContract::admit(CoreOp::PresentOnly, &wrong_result, false).is_none());
    let foreign_schema = crate::hir::TableSchema::Positional(vec![output]);
    assert!(NativeCallableContract::admit_reference(
        None,
        CoreOp::PresentOnly,
        &trim,
        Some(&foreign_schema),
        false,
    )
    .is_none());
}

#[test]
fn generic_geometry_composes_direct_and_first_class_views() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/first-class-geometry.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/first-class-geometry.stdout"),
    );
}

#[test]
fn first_class_geometry_preserves_rectangularity_and_section_faults() {
    for (expression, diagnostic) in [
        (
            "@ &|: [[1z 2z] [3z]]",
            "transpose requires a rectangular sequence",
        ),
        (
            "@@ &arr.sect ([0n 1n], [1n 1n], form [2n 2n] [1z 2z 3z 4z])",
            "arr.sect starts must be one-based",
        ),
    ] {
        let script = format!("<< arr\n!^ =>\n    ! print \"before\"\n    ! print ({expression})\n");
        let syntax = parser::parse(&script).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let error = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                        )
                    })
                    .unwrap_err();
                (error, output)
            };
            let hir = run(ExecutionBackend::Hir);
            assert_eq!(hir.1, b"before\n");
            assert!(hir.0.message.contains(diagnostic), "{}", hir.0);
            assert_eq!(run(ExecutionBackend::Vm), hir);
        }
    }
}

#[test]
fn first_class_geometry_requires_exact_dimensions_payloads_and_no_table_layout() {
    let source = Type::dense_array(Type::Prim(Prim::Z));
    let dimensions = Type::Seq(Box::new(Type::Prim(Prim::N)));
    let unary = |output| Type::Fun(Box::new(source.clone()), Box::new(output));
    let section = |counts, output| {
        Type::Fun(
            Box::new(dimensions.clone()),
            Box::new(Type::Fun(Box::new(counts), Box::new(unary(output)))),
        )
    };
    let foreign = Type::dense_array(Type::Prim(Prim::B));
    let good = section(dimensions.clone(), source.clone());
    assert_eq!(
        NativeCallableContract::admit(CoreOp::ArraySection, &good, false),
        Some(NativeCallableContract::ValueTransport)
    );
    assert!(NativeCallableContract::admit(
        CoreOp::ArraySection,
        &section(dimensions.clone(), foreign.clone()),
        false,
    )
    .is_none());
    assert!(NativeCallableContract::admit(
        CoreOp::ArraySection,
        &section(Type::Seq(Box::new(Type::Prim(Prim::Z))), source.clone()),
        false,
    )
    .is_none());
    assert!(NativeCallableContract::admit(CoreOp::Transpose, &unary(foreign), false).is_none());
    assert!(NativeCallableContract::admit(CoreOp::ArrayRavel, &unary(dimensions), false).is_none());
    let layout = crate::hir::TableSchema::Positional(vec![Type::Prim(Prim::Z)]);
    assert!(NativeCallableContract::admit_reference(
        None,
        CoreOp::ArraySection,
        &good,
        Some(&layout),
        false,
    )
    .is_none());
}

#[test]
fn first_class_collection_assembly_preserves_orders_and_generic_payloads() {
    compare_instances(
        r#"
<< df
decorate(data:#.{id:~a},labels:[s]):#.{id:~a,label:s} :=
    @ (@ &df.extend .{label := labels}) data
reverse_rows:#.{id:z,label:s} -> #.{id:z,label:s} := &rev
glue:#.{id:z,label:s} -> #.{id:z,label:s} -> #.{id:z,label:s} := &df.concat
reverse_text:s -> s := &rev
reverse_seq:[~a] -> [~a] := &rev
concat_seq := &df.concat
rows := decorate #[.{id := 1z} .{id := 2z}] ["one" "two"]
empty:#.{id:s} := #[]
joined := @@ glue (rows, @ reverse_rows rows)
!^ =>
    ! print joined
    ! print (df.schema (decorate empty []))
    ! print (@@ concat_seq ([1z], [2z 3z]))
    ! print (@: reverse_seq [[1z 2z] [3z 4z]])
    ! print (@ reverse_text "abc")
"#,
        b"#[{id := 1; label := one} {id := 2; label := two} {id := 2; label := two} {id := 1; label := one}]\n[(id, s) (label, s)]\n[1 2 3]\n[[2 1] [4 3]]\ncba\n",
    );
}

#[test]
fn first_class_table_constructor_composes_with_extension_concat_and_reverse() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/first-class-table-assembly.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/first-class-table-assembly.stdout"),
    );
}

#[test]
fn first_class_column_constructor_rejects_mismatched_columns_and_layout() {
    let syntax = parser::parse("make:.{id:[~a]} -> #.{id:~a} := & #:\n").unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let reference = source.node(source.groups[0][0].body);
    let admit = |signature: &Type, schema: Option<&crate::hir::TableSchema>| {
        NativeCallableContract::admit_reference(
            Some(source),
            CoreOp::TableFrom,
            signature,
            schema,
            true,
        )
    };
    assert_eq!(
        admit(&reference.ty, reference.table_schema.as_deref()),
        Some(NativeCallableContract::ValueTransport)
    );
    assert!(admit(&reference.ty, None).is_none());
    let foreign = crate::hir::TableSchema::Positional(vec![Type::Prim(Prim::S)]);
    assert!(admit(&reference.ty, Some(&foreign)).is_none());
    let Type::Fun(_, output) = &reference.ty else {
        panic!("expected column-record callable");
    };
    let wrong = Type::Fun(Box::new(Type::Prim(Prim::S)), output.clone());
    assert!(admit(&wrong, reference.table_schema.as_deref()).is_none());
}

#[test]
fn first_class_table_assembly_preserves_length_and_live_layout_faults() {
    for (expression, expected) in [
        (
            "@@ &df.extend (.{label := [\"a\"]}, #[.{id := 1z} .{id := 2z}])",
            "length",
        ),
        (
            "@@ &df.concat (#[.{a := 1z,b := \"x\"}], #[.{b := \"y\",a := 2z}])",
            "concatenation requires matching collection kinds and table schemas",
        ),
        ("@ & #: .{id := [1z], label := [\"a\" \"b\"]}", "length"),
    ] {
        let script = format!("<< df\n!^ =>\n    ! print \"before\"\n    ! print ({expression})\n");
        let syntax = parser::parse(&script).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let error = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                        )
                    })
                    .unwrap_err();
                (error, output)
            };
            let hir = run(ExecutionBackend::Hir);
            assert_eq!(hir.1, b"before\n");
            assert!(hir.0.message.contains(expected), "{}", hir.0);
            assert_eq!(run(ExecutionBackend::Vm), hir);
        }
    }
}

#[test]
fn abstract_row_table_sets_preserve_equality_and_live_layout() {
    compare_instances(
        r#"
<< df
unique(rows:#~a):#~a | eq ~a := @ &df.distinct rows
merge(left:#~a,right:#~a):#~a | eq ~a := @ (@ &df.union left) right
direct(rows:#~a):#~a | eq ~a := df.distinct rows
retain(left:#~a):#~a -> #~a | eq ~a := \right -> @@ &df.union (left,right)
left := #[.{b := "x",a := 1z} .{b := "x",a := 1z}]
right := #[.{a := 1z,b := "x"} .{a := 3z,b := "z"}]
saved := merge left right
early := direct left
!^ =>
    ! print saved
    ! print early
    ! print (unique #[(1z,"a") (1z,"a") (2z,"b")])
    ! print (@ (retain left) right)
    ! print (df.schema (unique ([: 0n left)))
"#,
        b"#[{b := x; a := 1} {b := z; a := 3}]\n#[{b := x; a := 1}]\n#[(1, a) (2, b)]\n#[{b := x; a := 1} {b := z; a := 3}]\n[(b, s) (a, z)]\n",
    );
}

#[test]
fn abstract_row_table_set_references_require_lexical_equality_and_no_static_layout() {
    let syntax =
        parser::parse("<< df\nmerge(l:#~a,r:#~a):#~a | eq ~a := @@ &df.union (l,r)").unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let body = source.groups[0][0].body;
    let ExprKind::Call(_, operands) = &source.node(body).kind else {
        panic!("expected a tuple application");
    };
    let reference = operands[0];
    let admitted = |source: &HirProgram| {
        let bindings = captura::CapturaBindings::new(source, true);
        let scopes = evidence_scope::EvidenceScopes::derive(source, &bindings).unwrap();
        map_site::leaf_reference(source, reference, true, None, Some((&scopes, body)))
    };
    assert!(admitted(source));
    let mut forged = source.clone();
    forged.groups[0][0].scheme.constraints.clear();
    assert!(!admitted(&forged));
    let mut forged = source.clone();
    forged.arena[reference.0].table_schema =
        Some(std::rc::Rc::new(crate::hir::TableSchema::Positional(vec![
            Type::Prim(Prim::N),
        ])));
    assert!(!admitted(&forged));
}

#[test]
fn generic_cross_join_references_specialize_rows_and_preserve_product_order() {
    compare_instances(
        r#"
<< df
cross := &df.cross
paired(left:#~a,right:#~b):#(~a,~b) := @@ cross (left,right)
prefix(left:#.{id:~a},right:#.{label:~b}):#(.{id:~a}, .{label:~b}) :=
    @ (@ &df.cross left) right
left := #[.{id := 2z} .{id := 1z}]
right := #[.{label := "b"} .{label := "a"}]
saved := paired left right
!^ =>
    ! print saved
    ! print (prefix left right)
    ! print (paired #[(3z,"pos")] #[(7n, 1b)])
    ! print (df.schema (paired ([: 0n left) right))
"#,
        b"#[({id := 2}, {label := b}) ({id := 2}, {label := a}) ({id := 1}, {label := b}) ({id := 1}, {label := a})]\n\
#[({id := 2}, {label := b}) ({id := 2}, {label := a}) ({id := 1}, {label := b}) ({id := 1}, {label := a})]\n\
#[((3, pos), (7, 1b))]\n\
[(1, .{id:z;}) (2, .{label:s;})]\n",
    );
}

#[test]
fn generic_cross_join_reference_preserves_output_limit_and_effect_prefix() {
    let syntax = parser::parse(
        r#"
<< df
cross := &df.cross
!^ =>
    ! print "begin"
    ! print (@@ cross (#[.{id := 1z} .{id := 2z}], #[.{name := "a"} .{name := "b"}]))
"#,
    )
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend| {
            let mut output = Vec::new();
            let mut options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            options.resources.max_elements = 3;
            let error = backend
                .during(|| {
                    prepared.run_with_host_options(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        options,
                    )
                })
                .unwrap_err();
            (error, output)
        };
        let (error, output) = run(ExecutionBackend::Hir);
        assert!(error
            .message
            .contains("cross join output row limit exceeded"));
        assert_eq!(output, b"begin\n");
        assert_eq!(run(ExecutionBackend::Vm), (error, output));
    }
}

#[test]
fn generic_cross_join_reference_rejects_reversed_rows_and_missing_schema() {
    let syntax = parser::parse("<< df\ncross := &df.cross\n").unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let node = source
        .arena
        .iter()
        .find(|node| {
            matches!(
                node.kind,
                ExprKind::Reference(Target::Builtin(CoreOp::CrossJoin))
            )
        })
        .unwrap();
    let admit = |signature: &Type, layout: Option<&crate::hir::TableSchema>| {
        NativeCallableContract::admit_reference(
            Some(source),
            CoreOp::CrossJoin,
            signature,
            layout,
            true,
        )
    };
    assert_eq!(
        admit(&node.ty, node.table_schema.as_deref()),
        Some(NativeCallableContract::ValueTransport)
    );
    assert!(admit(&node.ty, None).is_none());
    let mut reversed = node.ty.clone();
    let Type::Fun(_, rest) = &mut reversed else {
        panic!("expected left table")
    };
    let Type::Fun(_, output) = rest.as_mut() else {
        panic!("expected right table")
    };
    let Type::Table(row) = output.as_mut() else {
        panic!("expected a result table")
    };
    let Type::Tuple(items) = row.as_mut() else {
        panic!("expected a pair of result rows")
    };
    items.swap(0, 1);
    let reversed_layout = source.instance_schema(&reversed).unwrap();
    assert!(admit(&reversed, Some(&reversed_layout)).is_none());
}

#[test]
fn first_class_table_sets_preserve_live_layout_and_lexical_equality() {
    compare_instances(
        r#"
<< df
unique(rows:#.{a:~a,b:s}):#.{a:~a,b:s} | eq ~a := @ &df.distinct rows
merge(left:#.{a:~a,b:s},right:#.{a:~a,b:s}):#.{a:~a,b:s} | eq ~a :=
    @ (@ &df.union left) right
saved := unique #[.{a := 2z,b := "y"} .{a := 2z,b := "y"}]
!^ =>
    ! print saved
    left := #[.{b := "x",a := 1z} .{b := "x",a := 1z}]
    right := #[.{a := 1z,b := "x"} .{a := 3z,b := "z"}]
    ! print (merge left right)
    ! print (@ &df.distinct #[(1z,"a") (1z,"a") (2z,"b")])
    ! print (unique ([: 0n left))
"#,
        b"#[{a := 2; b := y}]\n#[{b := x; a := 1} {b := z; a := 3}]\n#[(1, a) (2, b)]\n#[]\n",
    );
}

#[test]
fn first_class_table_union_rejects_missing_schema_or_foreign_right_row() {
    let syntax = parser::parse(
        "<< df\nmerge(l:#.{id:~a},r:#.{id:~a}):#.{id:~a} | eq ~a := @@ &df.union (l,r)",
    )
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let def = &source.groups[0][0];
    let ExprKind::Call(_, operands) = &source.node(def.body).kind else {
        panic!("expected a tuple application");
    };
    let reference = operands[0];
    let admitted = |source: &HirProgram| {
        let bindings = captura::CapturaBindings::new(source, true);
        let scopes = evidence_scope::EvidenceScopes::derive(source, &bindings).unwrap();
        map_site::leaf_reference(source, reference, true, None, Some((&scopes, def.body)))
    };
    assert!(admitted(source));
    let mut forged = source.clone();
    forged.arena[reference.0].table_schema = None;
    assert!(!admitted(&forged));
    let mut forged = source.clone();
    let Type::Fun(_, tail) = &mut forged.arena[reference.0].ty else {
        panic!("expected the left table signature");
    };
    let Type::Fun(right, _) = tail.as_mut() else {
        panic!("expected the right table signature");
    };
    **right = Type::Table(Box::new(Type::Tuple(vec![Type::Prim(Prim::B)])));
    assert!(!admitted(&forged));
}

#[test]
fn generic_set_operations_use_lexical_equality() {
    let script = r#"
<< df
unique(items:[~a]):[~a] | eq ~a := =. items
unique_rows(rows:#.{id:~a}):#.{id:~a} | eq ~a := df.distinct rows
merge_rows(left:#.{id:~a},right:#.{id:~a}):#.{id:~a} | eq ~a := df.union left right
!^ =>
    ! print (@ &unique [[1z] [1z] [2z]])
    ! print (unique_rows #[.{id := "a"} .{id := "a"}])
    ! print (merge_rows #[.{id := 2z} .{id := 1z}] #[.{id := 1z} .{id := 3z}])
"#;
    compare_instances(
        script,
        b"[[1] [2]]\n#[{id := a}]\n#[{id := 2} {id := 1} {id := 3}]\n",
    );

    let parsed = parser::parse(script).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let source = prepared.hir();
    for def in source.groups.iter().flatten() {
        if !scalar_evidence::definition(def) {
            continue;
        }
        let admit = |def: &Definition| {
            super::super::NativeKernelSite::admit_leaf_with_equality(
                ExecutionIr::from_prepared(source),
                def.body,
                |item| scalar_evidence::structural_class(crate::types::Class::Eq, item, Some(def)),
            )
        };
        assert!(admit(def).is_some());
        let mut forged = def.clone();
        forged.scheme.constraints[0].class = crate::types::Class::Num;
        assert!(admit(&forged).is_none());
    }

    let mut forged = source.clone();
    let unique = source
        .groups
        .iter()
        .flatten()
        .find(|def| {
            matches!(
                source.node(def.body).kind,
                ExprKind::Call(Target::Builtin(CoreOp::Distinct), _)
            )
        })
        .unwrap();
    let reference = forged.arena.iter_mut().find(|node| {
        matches!(node.kind, ExprKind::Reference(Target::Symbol(id)) if id == unique.symbol)
    }).unwrap();
    let function = Type::Fun(Box::new(Type::Prim(Prim::Z)), Box::new(Type::Prim(Prim::Z)));
    let items = Type::Seq(Box::new(function));
    reference.ty = Type::Fun(Box::new(items.clone()), Box::new(items));
    assert!(super::super::validate::scalar_callable_instances(&forged).is_err());
}

#[test]
fn relational_sets_preserve_first_occurrences_and_left_schema() {
    compare_instances(
        r#"
<< df
left:#.{id:z,label:s} := #[.{id := 1z, label := "a"} .{label := "a", id := 1z} .{id := 2z, label := "b"}]
right:#.{label:s,id:z} := #[.{label := "b", id := 2z} .{label := "c", id := 3z}]
empty:#.{label:s,id:z} := #[]
unique := df.distinct left
combine(a:#.{id:z,label:s},b:#.{label:s,id:z}) := df.union a b
!^ =>
    ! print unique
    ! print (combine left right)
    ! print (df.schema (df.union empty left))
    ! print (=. [.{a := 1z, b := 2z} .{b := 2z, a := 1z} .{a := 3z, b := 4z}])
    ! print (df.distinct #[(1z,?1 "a") (1z,?1 "a") (2z,?0)])
"#,
        b"#[{id := 1; label := a} {id := 2; label := b}]\n\
#[{id := 1; label := a} {id := 2; label := b} {id := 3; label := c}]\n\
[(label, s) (id, z)]\n\
[{a := 1; b := 2} {a := 3; b := 4}]\n\
#[(1, ?1 a) (2, ?0)]\n",
    );
}

#[test]
fn table_assembly_preserves_columns_rows_and_work() {
    compare_instances(
        r#"
<< df
left := #: .{id := [1z 2z], value := [?1 "a" ?0]}
right:#.{id:z,value:?s} := #[.{id := 3z, value := ?1 "c"}]
extended := df.extend .{flag := [1b 0b]} left
no_rows:#.{id:z} := #[]
no_notes:[s] := []
combine(a:#.{id:z,value:?s},b:#.{id:z,value:?s}) := df.concat a b
!^ =>
    ! print left
    ! print extended
    ! print (combine left right)
    ! print (df.schema (df.extend .{note := no_notes} no_rows))
    ! print (+: [1z] [2z 3z])
"#,
        b"#[{id := 1; value := ?1 a} {id := 2; value := ?0}]\n\
#[{id := 1; value := ?1 a; flag := 1b} {id := 2; value := ?0; flag := 0b}]\n\
#[{id := 1; value := ?1 a} {id := 2; value := ?0} {id := 3; value := ?1 c}]\n\
[(id, z) (note, s)]\n\
[1 2 3]\n",
    );
}

#[test]
fn table_pivot_uses_lexically_constrained_hash_keys() {
    let script = r#"
<< df
pivot(rows:#(~a,s,z)):#.{key:~a,cells:{s:z}} | hash ~a :=
    df.pivot &.1 &.2 &.3 rows
!^ =>
    ! print (pivot #[(2z,"left",1z) (2z,"right",3z)])
    ! print (pivot #[("key","field",5z)])
"#;
    let parsed = parser::parse(script).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let source = prepared.hir();
    let (group, slot, body) = source
        .groups
        .iter()
        .enumerate()
        .find_map(|(group, definitions)| {
            definitions.iter().enumerate().find_map(|(slot, def)| {
                matches!(
                    &source.node(def.body).kind,
                    ExprKind::Call(Target::Builtin(CoreOp::TablePivot), _)
                )
                .then_some((group, slot, def.body))
            })
        })
        .unwrap();
    let owner = Origin::Named {
        group: group as u32,
        slot: slot as u32,
    };
    assert!(TableReshapeSite::admit(source, body, None).is_none());
    assert!(TableReshapeSite::admit(source, body, Some(owner)).is_some());

    compare_instances(
        script,
        b"#[{key := 2; cells := #{left : 1; right : 3}}]\n#[{key := key; cells := #{field : 5}}]\n",
    );
}

#[test]
fn table_pivot_preserves_first_keys_labels_and_work() {
    compare_instances(
        r#"
<< df
t := #[ (2.00d,"right",7z) (1.200d,"third",4z) (2.0d,"left",13z) (1.2d,"right",9z) ]
key(row:(d,s,z)):d := .1 row
label(row:(d,s,z)):s := .2 row
value(row:(d,s,z)):z := .3 row
p := df.pivot &key &label &value t
!^ =>
    ! print p
    ! print (df.pivot &key &label &value ([: 0n t))
"#,
        b"#[{key := 2.00; cells := #{right : 7; left : 13}} {key := 1.200; cells := #{third : 4; right : 9}}]\n#[]\n",
    );
}

#[test]
fn indexed_sequences_keep_stable_grade_and_optional_selection() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/indexed-sequences.flx"),
        b"[2 3 1 4]\n[2 4 3 1]\n[[3 2] [2 4] [4 1]]\n[]\n?1 [1 2 2]\n?0\n",
    );
}

#[test]
fn indexed_sequences_reject_forged_grade_keys_and_selection_elements() {
    let syntax = parser::parse(include_str!(
        "../../../../tests/fixtures/consummatio/indexed-sequences.flx"
    ))
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let (grade, selector) = source
        .arena
        .iter()
        .enumerate()
        .find_map(|(idx, node)| match &node.kind {
            ExprKind::Call(Target::Builtin(CoreOp::ArrayGrade), args) => {
                Some((ExprId(idx), args[0]))
            }
            _ => None,
        })
        .unwrap();
    let mut forged = source.clone();
    let Type::Fun(_, output) = &mut forged.arena[selector.0].ty else {
        unreachable!()
    };
    **output = Type::Prim(Prim::B);
    assert!(SortSite::admit(&forged, grade, None).is_none());

    let select = source
        .arena
        .iter()
        .position(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::ArraySelect), _)
            )
        })
        .map(ExprId)
        .unwrap();
    let mut forged = source.clone();
    forged.arena[select.0].ty = Type::Optional(Box::new(Type::Seq(Box::new(Type::Prim(Prim::B)))));
    assert!(super::super::NativeKernelSite::admit_leaf(
        ExecutionIr::from_prepared(&forged),
        select,
    )
    .is_none());
}

#[test]
fn dense_derived_contraction_preserves_order_empty_cells_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/dense-derived-contraction.flx"),
        b"array [2 2] [?1 -20 ?1 -24 ?1 -41 ?1 -48]\narray [] [?1 -28]\narray [2 2] [?0 ?0 ?0 ?0]\n",
    );
}

#[test]
fn dense_single_axis_preserves_packed_paths_strides_and_scan_seeds() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/dense-single-axis.flx"),
        b"array [2] [?1 13 ?1 24]\narray [2] [1b 1b]\narray [3 2] [7 7 71 72 713 724]\narray [2 2] [1 13 2 24]\narray [2 2] [1 2 4 6]\narray [2] [4 6]\narray [2] [?0 ?0]\narray [2 1] [7 7]\n",
    );
}

#[test]
fn dense_geometry_preserves_strided_cells_and_empty_shapes() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/dense-geometry.flx"),
        b"array [2] [1 5]\n?1 2\n?0\n?0\n6\narray [3 2] [1 4 2 5 3 6]\narray [0 2] []\n",
    );
}

#[test]
fn dense_geometry_rejects_forged_element_types() {
    let syntax = parser::parse(include_str!(
        "../../../../tests/fixtures/consummatio/dense-geometry.flx"
    ))
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    for operation in [
        CoreOp::ArrayAt,
        CoreOp::ArrayAxes,
        CoreOp::ArrayDiag,
        CoreOp::ArrayReshape,
        CoreOp::ArrayStack,
    ] {
        let origin = source.arena.iter().position(|node| {
            matches!(node.kind, ExprKind::Call(Target::Builtin(actual), _) if actual == operation)
        }).map(ExprId).unwrap();
        let admit = |source| {
            super::super::NativeKernelSite::admit_leaf(ExecutionIr::from_prepared(source), origin)
        };
        assert!(admit(source).is_some());
        let mut forged = source.clone();
        let wrong = Type::Prim(Prim::B);
        forged.arena[origin.0].ty = if operation == CoreOp::ArrayAt {
            Type::Optional(Box::new(wrong))
        } else {
            Type::dense_array(wrong)
        };
        assert!(admit(&forged).is_none());
    }
}

#[test]
fn dense_axis_reductions_preserve_axis_order_empty_lanes_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/dense-axis-reductions.flx"),
        b"array [] [?1 1324]\narray [] [1234]\narray [2] [1b 1b]\narray [2] [?0 ?0]\narray [2] [7 7]\narray [0] []\narray [] [10]\narray [2] [4 6]\n",
    );
}

#[test]
fn reduction_overloads_preserve_callback_order_empty_lanes_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/reduction-overloads.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/reduction-overloads.stdout"),
    );
}

#[test]
fn reduction_references_preserve_work_across_partial_tuple_and_callback_uses() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/reduction-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/reduction-references.stdout"),
    );
}

#[test]
fn generalized_reduction_reference_reifies_each_checked_instance() {
    compare_instances(
        r#"pick(a:~item,b:~item):~item := a
poly : (~item -> ~item -> ~item) -> [~item] -> ?~item := &@/
pass(xs:[~item]): ?~item := @@ poly (&pick, xs)
!^ =>
    ! print (pass [2z 3z])
    ! print (@@ poly (&pick, ["a" "b"]))
"#,
        b"?1 2\n?1 a\n",
    );
}

#[test]
fn relational_references_preserve_rows_order_and_work_across_application_stages() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/join-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/join-references.stdout"),
    );
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/selection-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/selection-references.stdout"),
    );
}

#[test]
fn grouping_and_reshape_references_preserve_order_layout_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/group-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/group-references.stdout"),
    );
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/reshape-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/reshape-references.stdout"),
    );
}

#[test]
fn optional_defaults_and_counted_iteration_preserve_effect_order_and_work_cutoffs() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/eager-control.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/eager-control.stdout"),
    );
}

#[test]
fn asof_checks_controls_and_right_key_order_before_requesting_any_left_key() {
    for (controls, expected) in [
        ("2z ?0", "as-of direction must be"),
        ("0z (?1 -1z)", "as-of tolerance must be nonnegative"),
        ("0z ?0", "as-of right keys must be sorted nondecreasing"),
    ] {
        let source = format!(
            "<< df\nkey(row:.{{t:z}}):z := .t row\nleft_key(row:.{{t:z}}):z := :z (/ .t row 0z)\nleft := #: .{{t := [1z]}}\nright := #: .{{t := [2z 1z]}}\n!^ =>\n    ! print \"before\"\n    ! print (df.asof &left_key &key {controls} left right)\n"
        );
        let syntax = parser::parse(&source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let fault = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let error = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                        )
                    })
                    .unwrap_err();
                (output, error.structured().unwrap().primary, error.message)
            };
            let hir = fault(ExecutionBackend::Hir);
            assert_eq!(hir.0, b"before\n");
            assert!(hir.2.contains(expected), "{hir:?}");
            assert_eq!(fault(ExecutionBackend::Vm), hir);
        }
    }
}

#[test]
fn explicit_pipelines_preserve_stage_scope_typed_exits_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/explicit-pipelines.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/explicit-pipelines.stdout"),
    );
}

#[test]
fn eager_control_reports_the_first_authored_fault() {
    for source in [
        r#"
late := ! =>
    noticed := ! print "fallback"
    7z
!^ =>
    ! print "before"
    ! print (?? (! late) (?1 (:z (/ 1z 0z))))
"#,
        r#"
step(x:z):z := (? =>
    = x 0z : :z (/ 1z 0z)
    _ : - x 1z
)
!^ =>
    ! print "before"
    ! print (@ (@** 184467440737095516160n &step) 2z)
"#,
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let fault = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let error = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                        )
                    })
                    .unwrap_err();
                (output, error.structured().unwrap().primary, error.message)
            };
            let hir = fault(ExecutionBackend::Hir);
            assert_eq!(hir.0, b"before\n");
            assert!(hir.2.contains("division by zero"), "{hir:?}");
            assert_eq!(fault(ExecutionBackend::Vm), hir);
        }
    }
}

#[test]
fn implicit_dense_reducers_validate_rank_before_entering_a_callback() {
    for call in [
        "@/ &broken scalar",
        "/: &broken 7z scalar",
        "arr.scan &broken 7z scalar",
    ] {
        let source = format!(
            "<< arr\nbroken(a:z,b:z):z := :z (/ a 0z)\nscalar := form [] [2z]\n!^ =>\n    ! print ({call})\n"
        );
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let fault = |backend: ExecutionBackend| {
                let error = backend
                    .during(|| crate::run_source_with_options(&source, options))
                    .unwrap_err();
                (error.structured().unwrap().primary, error.message)
            };
            let hir = fault(ExecutionBackend::Hir);
            assert!(hir.1.contains("rank zero has none"), "{hir:?}");
            assert_eq!(fault(ExecutionBackend::Vm), hir);
        }
    }
}

#[test]
fn dense_native_kernels_preserve_geometry_payloads_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/dense-native-kernels.flx"),
        b"array [2 2] [1 2 2 3]\n?1 array [2] [2 1]\n?0\n?1 array [3] [2 1 3]\narray [] [14]\narray [2] [4 7]\n",
    );
}

#[test]
fn dense_native_kernels_reject_forged_axes_and_output_types() {
    let syntax = parser::parse(include_str!(
        "../../../../tests/fixtures/consummatio/dense-native-kernels.flx"
    ))
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    for (index, node) in source.arena.iter().enumerate() {
        let ExprKind::Call(Target::Builtin(operation), operands) = &node.kind else {
            continue;
        };
        if !operation.callback_free_tensor() {
            continue;
        }
        let admit = |source| {
            super::super::NativeKernelSite::admit_leaf(
                ExecutionIr::from_prepared(source),
                ExprId(index),
            )
        };
        assert!(admit(source).is_some());
        let mut forged = source.clone();
        forged.arena[index].ty = Type::Prim(Prim::B);
        assert!(admit(&forged).is_none());
        let mut forged = source.clone();
        forged.arena[operands[0].0].ty = Type::Prim(Prim::B);
        assert!(admit(&forged).is_none());
    }
}

#[test]
fn aligned_multi_input_preserves_sequences_arrays_and_derived_pairs() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/aligned-multi-input.flx"),
        b"[135 246]\narray [2 2] [135 145 235 245]\n37\n[]\n",
    );
}

#[test]
fn dense_multi_input_preserves_broadcast_and_cartesian_order() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/dense-multi-input.flx"),
        b"array [2 2] [23 23 23 23]\narray [2 2] [231 231 231 231]\narray [2 1 2] [134 135 234 235]\narray [0] []\n",
    );
}

#[test]
fn dense_cell_maps_preserve_window_order_empty_frames_and_nested_cells() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/dense-cell-map.flx"),
        b"array [2] [3 3]\narray [2 2] [array [2] [1 2] array [2] [2 3] array [2] [4 5] array [2] [5 6]]\narray [2] [array [3] [1 2 3] array [3] [4 5 6]]\narray [2] [0 0]\narray [2 0] []\n",
    );
}

#[test]
fn dense_references_preserve_shapes_and_work_across_application_stages() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/dense-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/dense-references.stdout"),
    );
}

#[test]
fn dense_pairwise_owns_broadcast_outer_empty_and_scalar_shapes() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/dense-pairwise.flx"),
        b"array [2 3] [13 14 15 23 24 25]\narray [2 3] [13 14 15 23 24 25]\narray [0] []\narray [2] [71 72]\narray [2] [6 6]\n",
    );
}

#[test]
fn table_reshape_preserves_row_order_empty_schemas_and_work() {
    compare_instances(
        r#"
<< df
rows := #[("a",[1z 2z]) ("b",[])]
empty := [: 0n rows
values(row:(s,[z])):[z] := .2 row
pick(row:(s,[z])) := [("column", # .2 row)]
exploded := df.explode &values rows
unpivoted := df.unpivot &pick rows
!^ =>
    ! print exploded
    ! print unpivoted
    ! print (df.explode &.2 empty)
    ! print (df.unpivot &pick empty)
"#,
        b"#[((a, [1 2]), 1) ((a, [1 2]), 2)]\n#[((a, [1 2]), column, 2) ((b, []), column, 0)]\n#[]\n#[]\n",
    );
}

#[test]
fn collection_windows_preserve_live_schemas_unicode_and_work() {
    compare_instances(
        r#"
<< df
rows:#.{label:s,id:z} := #[.{label := "a", id := 1z} .{label := "b", id := 2z}]
last := df.drop 1n (rev rows)
!^ =>
    ! print last
    ! print (df.schema (df.take 0n last))
    ! print (sect 2n 5n [1z 2z 3z])
    ! print (rev ([: 2n "éλx"))
    ! print (,. [[1z 2z] [] [3z]])
    ! print (|: [[1z 2z 3z] [4z 5z 6z]])
"#,
        "#[{label := a; id := 1}]\n[(label, s) (id, z)]\n[2 3]\nλé\n[1 2 3]\n[[1 4] [2 5] [3 6]]\n"
            .as_bytes(),
    );
}

#[test]
fn composed_record_lenses_preserve_generic_and_open_layouts() {
    compare_instances(
        r#"
<< rec
get(row:.{nested:.{value:~a, flag:b}, | ~r}):~a :=
    rec.get (rec.then (rec.path &.nested) (rec.path &.value)) row
change(row:.{nested:.{value:z, flag:b}, | ~r}):.{nested:.{value:z, flag:b}, | ~r} :=
    rec.set (rec.then (rec.path &.nested) (rec.path &.value)) 23z row
!^ =>
    ! print (get .{extra := "side", nested := .{flag := 1b, value := 7z}})
    ! print (get .{nested := .{value := "typed", flag := 1b}})
    ! print (change .{extra := "side", nested := .{flag := 0b, value := 9z}})
"#,
        b"7\ntyped\n{extra := side; nested := {flag := 0b; value := 23}}\n",
    );
}

#[test]
fn composed_record_lenses_reject_a_mismatched_intermediate_type() {
    let parsed = parser::parse(
        "<< rec\nget(row:.{nested:.{value:z}, | ~r}):z := rec.get (rec.then (rec.path &.nested) (rec.path &.value)) row",
    ).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let mut source = prepared.hir().clone();
    let (index, inner) = source
        .arena
        .iter()
        .enumerate()
        .find_map(|(index, node)| {
            if let ExprKind::Call(Target::Builtin(CoreOp::RecThen), args) = &node.kind {
                let [_, inner] = args.as_slice() else {
                    return None;
                };
                Some((ExprId(index), *inner))
            } else {
                None
            }
        })
        .unwrap();
    let admit = |source: &HirProgram, strict| {
        super::super::NativeKernelSite::admit_record_lens(
            ExecutionIr::from_prepared(source),
            index,
            strict,
        )
        .is_some()
    };
    assert!(admit(&source, true));
    assert!(!admit(&source, false));
    let Type::Applied(_, args) = &mut source.arena[inner.0].ty else {
        unreachable!()
    };
    args[0] = Type::Prim(Prim::Z);
    assert!(!admit(&source, true));
}

#[test]
fn record_update_callbacks_preserve_nested_and_optional_rows() {
    compare_instances(
        r#"
<< rec
increment(x:z):z := + x 1z
update(row:.{value:z, | ~r}):.{value:z, | ~r} :=
    rec.over (rec.path &.value) &increment row
maybe(row:?.{value:z, | ~r}):?.{value:z, | ~r} :=
    rec.over_some (rec.path &.value) &increment row
nested(row:.{inner:.{value:z, flag:b}, | ~r}):.{inner:.{value:z, flag:b}, | ~r} :=
    rec.over (rec.then (rec.path &.inner) (rec.path &.value)) &increment row
patch(row:.{value:z, flag:b}):.{value:z, flag:b} :=
    rec.over (rec.path &.value) &increment row
!^ =>
    ! print (update .{note := "kept", value := 7z})
    ! print (maybe (?1 .{value := 9z, spare := 1b}))
    missing:?.{value:z, flag:b} := ?0
    ! print (@ &maybe missing)
    ! print (nested .{note := "kept", inner := .{flag := 1b, value := 5z}})
    ! print (rec.over (rec.path &.inner) &patch .{inner := .{value := 11z, flag := 0b}})
"#,
        b"{note := kept; value := 8}\n?1 {value := 10; spare := 1b}\n?0\n{note := kept; inner := {flag := 1b; value := 6}}\n{inner := {value := 12; flag := 0b}}\n",
    );
}

#[test]
fn composed_dense_factory_instantiates_its_captured_callables_independently() {
    compare_instances(
        r#"
rows := @. &(+/[1]) &(|:[2 1])
!^ =>
    ! print (,. (@ rows [|[1z 2z] [3z 4z]]))
    ! print (,. (@ rows [|[(/ 1q 2q) 1q] [2q 3q]]))
"#,
        b"[3 7]\n[3/2 5]\n",
    );
}

#[test]
fn scalar_lift_preserves_argument_order_and_publishes_each_completed_collection() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/scalar-lifts.flx"),
        b"([24 44 25 45], [24 26], [2 4], [4 5], [])\n([1 3], [2 -4])\n[cx(1, -2) cx(3, 4)]\n",
    );
}

#[test]
fn scalar_lift_stops_at_the_first_geometry_or_callback_fault() {
    for (operands, reason) in [
        ("[8z 9z 10z] [2z 0z 1z]", "division by zero"),
        (
            "[8z 9z 10z] [0z]",
            "aligned application requires equal sequence lengths",
        ),
    ] {
        let source = format!(
            "divide(x:z, y:z):q := / x y\n!^ =>\n    ! print \"before\"\n    ! print (divide {operands})\n    ! print \"after\""
        );
        let parsed = parser::parse(&source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let result = backend.during(|| {
                    prepared.run_with_host_options(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                    )
                });
                assert_eq!(output, b"before\n");
                let error = result.unwrap_err();
                assert!(error.to_string().contains(reason), "{backend:?}: {error}");
                error
            };
            assert_eq!(run(ExecutionBackend::Vm), run(ExecutionBackend::Hir));
        }
    }
}

#[test]
fn closed_record_calls_preserve_the_authored_field_order_in_every_application() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/closed-record-calls.flx"),
        b"{flag := 1b; id := 8}\n{flag := 0b; id := 9}\n{flag := 1b; id := 11}\n{flag := 0b; id := 12}\n{flag := 1b; id := 13}\n",
    );
    compare_instances(
        include_str!("../../../../tests/fixtures/transitus/structural.flx"),
        b"(19, 22, 24)\n24/5\n",
    );
}

#[test]
fn closed_record_call_equivalence_still_requires_the_same_labels_and_field_types() {
    let parsed = parser::parse(include_str!(
        "../../../../tests/fixtures/consummatio/closed-record-calls.flx"
    ))
    .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    let record = ir
        .program()
        .groups
        .iter()
        .flatten()
        .find_map(|def| {
            if !def.formals.is_empty() {
                return None;
            }
            let ExprKind::Call(Target::Symbol(_), args) = &ir.program().node(def.body).kind else {
                return None;
            };
            args.iter()
                .copied()
                .find(|arg| matches!(ir.program().node(*arg).ty, Type::Record(_)))
        })
        .unwrap();
    for (label, ty) in [("other", Prim::B), ("flag", Prim::Z)] {
        let mut forged = ir.program().clone();
        let Type::Record(row) = &mut forged.arena[record.0].ty else {
            unreachable!()
        };
        let field = row
            .fields
            .iter_mut()
            .find(|(name, _)| name == "flag")
            .unwrap();
        *field = (label.into(), Type::Prim(ty));
        assert!(verify::module(ExecutionIr::from_prepared(&forged), &image).is_err());
    }
}

#[test]
fn abrupt_aggregate_keeps_prefix_work_and_publication_order() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/structured-escapes.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/structured-escapes.stdout"),
    );
}

#[test]
fn abrupt_dictionary_verifier_checks_the_full_reserved_extent() {
    let parsed = parser::parse(
        "reject(u:()):{z:z}^s := ^ =>\n    #{ 1z : 10z, (^: \"key\") : 20z }\n\n!^ =>\n    ! print (reject ())\n",
    )
    .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::actions_with_seeded_choices(ir).unwrap();
    assert!(verify::module_with_seeded_choices(ir, &image).is_ok());
    let begin = image
        .code
        .iter_mut()
        .find(|instruction| {
            instruction.op
                == Instruction::Construct(Construct::Begin {
                    kind: Aggregate::Dictionary,
                    width: 2,
                })
        })
        .unwrap();
    begin.op = Instruction::Construct(Construct::Begin {
        kind: Aggregate::Dictionary,
        width: 1,
    });
    assert!(verify::module_with_seeded_choices(ir, &image).is_err());
}

#[test]
fn dictionary_equality_checks_rigid_types_and_the_eq_capability() {
    let parsed = parser::parse(include_str!(
        "../../../../tests/fixtures/consummatio/structured-dictionaries.flx"
    ))
    .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let source = ir.program();
    let (origin, operands) = source
        .arena
        .iter()
        .enumerate()
        .find_map(|(origin, node)| match &node.kind {
            ExprKind::Call(Target::Builtin(CoreOp::EqualWhole), operands) => {
                Some((ExprId(origin), operands))
            }
            _ => None,
        })
        .unwrap();
    let [left, right] = operands.as_slice() else {
        unreachable!()
    };
    let Type::Dict(key, _) = &source.node(*left).ty else {
        unreachable!()
    };
    assert!(super::super::NativeKernelSite::admit_dictionary_equality(ir, origin).is_some());

    let mut forged = source.clone();
    forged.arena[right.0].ty = Type::Dict(key.clone(), Box::new(Type::Prim(Prim::Z)));
    assert!(super::super::NativeKernelSite::admit_dictionary_equality(
        ExecutionIr::from_prepared(&forged),
        origin,
    )
    .is_none());
    let unit = Box::new(Type::Prim(Prim::Unit));
    let callable = Type::Fun(unit.clone(), unit);
    let no_eq = Type::Dict(key.clone(), Box::new(callable));
    forged.arena[left.0].ty = no_eq.clone();
    forged.arena[right.0].ty = no_eq;
    assert!(super::super::NativeKernelSite::admit_dictionary_equality(
        ExecutionIr::from_prepared(&forged),
        origin,
    )
    .is_none());
}

#[test]
fn constrained_reductions_keep_numeric_domains_across_calls_and_references() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/tacit-norm.flx"),
        b"(8, -8, 1/8, 1.728, 8)\n(5, 5)\narray [1] [5]\n",
    );
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/constrained-reductions.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/constrained-reductions.stdout"),
    );
}

const MATH_REFERENCES: &str =
    include_str!("../../../../tests/fixtures/consummatio/math-reference-instances.flx");

#[test]
fn polymorphic_math_references_preserve_startup_aliases_and_callback_work() {
    compare_instances(
        MATH_REFERENCES,
        include_bytes!("../../../../tests/fixtures/consummatio/math-reference-instances.stdout"),
    );
}

const RETAINED_ARITHMETIC: &str =
    include_str!("../../../../tests/fixtures/consummatio/retained-arithmetic.flx");
const NUMERIC_CALLABLE_RETURNS: &str =
    include_str!("../../../../tests/fixtures/consummatio/numeric-callable-returns.flx");

#[test]
fn generalized_unary_factory_specializes_its_retained_numeric_callable() {
    compare_instances(
        "flipped := @~ &-\nbound := @ flipped 3z\n!^ =>\n    ! print (@ bound 8z, @@ flipped (2.25d, 9.50d), @@ flipped (3z, 9z))\n",
        b"(5, 7.25, 6)\n",
    );
}

#[test]
fn retained_numeric_callables_keep_checked_domains_and_work() {
    for (source, expected) in [
        (
            RETAINED_ARITHMETIC,
            include_bytes!("../../../../tests/fixtures/consummatio/retained-arithmetic.stdout")
                .as_slice(),
        ),
        (
            NUMERIC_CALLABLE_RETURNS,
            include_bytes!(
                "../../../../tests/fixtures/consummatio/numeric-callable-returns.stdout"
            ),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/tacit-captured-fork.flx"),
            include_bytes!("../../../../tests/fixtures/consummatio/tacit-captured-fork.stdout"),
        ),
    ] {
        compare_instances(source, expected);
    }
}

#[test]
fn discarded_numeric_references_preserve_root_and_startup_work() {
    const ROOT: &str =
        include_str!("../../../../tests/fixtures/consummatio/discarded-numeric-reference-root.flx");
    const STARTUP: &str = concat!(
        include_str!(
            "../../../../tests/fixtures/consummatio/discarded-numeric-reference-initializers.flx"
        ),
        "!^ =>\n    ! print \"before\"\n    ! print collection\n",
    );
    for source in [ROOT, STARTUP] {
        compare_instances(source, b"before\n2\n");
    }
    reject_refutable_pattern_for_discarded_reference(STARTUP);
}

#[test]
fn discarded_comparison_references_preserve_root_and_startup_work() {
    const ROOT: &str = include_str!(
        "../../../../tests/fixtures/consummatio/discarded-comparison-reference-root.flx"
    );
    const STARTUP: &str = concat!(
        include_str!(
            "../../../../tests/fixtures/consummatio/discarded-comparison-reference-initializers.flx"
        ),
        "!^ =>\n    ! print \"before\"\n    ! print collection\n",
    );
    for source in [ROOT, STARTUP] {
        compare_instances(source, b"before\n2\n");
    }
    reject_refutable_pattern_for_discarded_reference(STARTUP);
}

fn reject_refutable_pattern_for_discarded_reference(source: &str) {
    let parsed = parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    let mut forged = ir.program().clone();
    let arm = forged
        .arena
        .iter_mut()
        .find_map(|node| match &mut node.kind {
            ExprKind::Match { arms, .. } => arms.first_mut(),
            _ => None,
        })
        .unwrap();
    arm.pattern.kind = crate::hir::ValuePatternKind::Unit;
    assert!(verify::module(ExecutionIr::from_prepared(&forged), &image).is_err());
}

#[test]
fn retained_arithmetic_requires_its_class_and_exact_scalar_signature() {
    let parsed = parser::parse(RETAINED_ARITHMETIC).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let source = ir.program();
    let image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    let mut forged = source.clone();
    let stored = forged
        .groups
        .iter_mut()
        .flatten()
        .find(|def| {
            matches!(
                source.node(def.body).kind,
                ExprKind::Reference(Target::Builtin(CoreOp::Add))
            )
        })
        .unwrap();
    let body = stored.body;
    stored.scheme.constraints[0].class = crate::types::Class::Eq;
    assert!(verify::module(ExecutionIr::from_prepared(&forged), &image).is_err());

    let mut forged = source.clone();
    let node = &mut forged.arena[body.0];
    let Type::Fun(_, residual) = &mut node.ty else {
        unreachable!()
    };
    let Type::Fun(_, output) = residual.as_mut() else {
        unreachable!()
    };
    **output = Type::Prim(Prim::B);
    assert!(!scalar_evidence::numeric_reference(node, |_| true));
    assert!(verify::module(ExecutionIr::from_prepared(&forged), &image).is_err());
}

#[test]
fn returned_callable_witness_requires_a_callable_argument() {
    let parsed = parser::parse(NUMERIC_CALLABLE_RETURNS).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let def = prepared
        .hir()
        .groups
        .iter()
        .flatten()
        .find(|def| def.formals.len() == 2 && !def.scheme.constraints.is_empty())
        .unwrap();
    assert!(scalar_evidence::definition(def));
    let mut bare = def.scheme.clone();
    let Type::Fun(_, residual) = &mut bare.ty else {
        unreachable!()
    };
    let Type::Fun(_, result) = residual.as_mut() else {
        unreachable!()
    };
    **result = bare.constraints[0].ty.clone();
    assert!(!scalar_evidence::signature(&bare, def.formals.len()));
}

#[test]
fn polymorphic_math_references_require_the_lexical_witness_and_exact_result() {
    let parsed = parser::parse(MATH_REFERENCES).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let source = ir.program();
    let image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    let mut forged = source.clone();
    let stored = forged
        .groups
        .iter_mut()
        .flatten()
        .find(|def| {
            matches!(
                source.node(def.body).kind,
                ExprKind::Reference(Target::Builtin(CoreOp::Sqrt))
            )
        })
        .unwrap();
    stored.scheme.constraints[0].class = crate::types::Class::Eq;
    assert!(verify::module(ExecutionIr::from_prepared(&forged), &image).is_err());

    let mut forged = source.clone();
    let reference = forged
        .arena
        .iter_mut()
        .find(|node| {
            matches!(
                node.kind,
                ExprKind::Reference(Target::Builtin(CoreOp::CheckedSqrt))
            )
        })
        .unwrap();
    let Type::Fun(_, output) = &mut reference.ty else {
        panic!("checked square-root signature");
    };
    **output = Type::Prim(Prim::R);
    assert!(!scalar_evidence::numeric_reference(reference, |_| true));
    assert!(verify::module(ExecutionIr::from_prepared(&forged), &image).is_err());
}

#[test]
fn numeric_templates_require_lexical_num_and_the_exact_checked_result() {
    use super::super::NativeKernelSite;
    let syntax = parser::parse(include_str!(
        "../../../../tests/fixtures/consummatio/tacit-norm.flx"
    ))
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let source = ir.program();
    let generic_sum = source
        .arena
        .iter()
        .position(|node| {
            matches!(node.ty, Type::Var(_))
                && matches!(node.kind, ExprKind::Call(Target::Builtin(CoreOp::Sum), _))
        })
        .map(ExprId)
        .unwrap();
    let generic_sqrt = source
        .arena
        .iter()
        .position(|node| {
            matches!(&node.kind, ExprKind::Call(Target::Builtin(CoreOp::Sqrt), items)
                if matches!(source.node(items[0]).ty, Type::Var(_)))
        })
        .map(ExprId)
        .unwrap();

    assert!(
        NativeKernelSite::admit_numeric_reduction_template(ir, generic_sum, |_| true).is_some()
    );
    assert!(
        NativeKernelSite::admit_numeric_reduction_template(ir, generic_sum, |_| false).is_none()
    );
    assert!(NativeKernelSite::admit_numeric_math_template(ir, generic_sqrt, |_| true).is_some());
    assert!(NativeKernelSite::admit_numeric_math_template(ir, generic_sqrt, |_| false).is_none());

    let mut forged = source.clone();
    forged.arena[generic_sum.0].ty = Type::Prim(Prim::B);
    forged.arena[generic_sqrt.0].ty = Type::Prim(Prim::B);
    let forged = ExecutionIr::from_prepared(&forged);
    assert!(
        NativeKernelSite::admit_numeric_reduction_template(forged, generic_sum, |_| true).is_none()
    );
    assert!(
        NativeKernelSite::admit_numeric_math_template(forged, generic_sqrt, |_| true).is_none()
    );
}

const NUMERIC_REDUCTION_INSTANCES: &str =
    include_str!("../../../../tests/fixtures/consummatio/numeric-reduction-instances.flx");

#[test]
fn numeric_reduction_instances_preserve_results_and_work_across_carriers() {
    compare_instances(
        NUMERIC_REDUCTION_INSTANCES,
        include_bytes!("../../../../tests/fixtures/consummatio/numeric-reduction-instances.stdout"),
    );
}

#[test]
fn numeric_reduction_instances_check_their_witness_and_result_carrier() {
    use super::super::NativeKernelSite;

    let syntax = parser::parse(NUMERIC_REDUCTION_INSTANCES).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let saved = source
        .groups
        .iter()
        .flatten()
        .find(|def| {
            matches!(
                source.node(def.body).kind,
                ExprKind::Reference(Target::Builtin(CoreOp::Min))
            )
        })
        .unwrap();
    assert!(scalar_evidence::value_definition(source, saved));
    let mut forged = saved.clone();
    forged.scheme.constraints[0].class = crate::types::Class::Ord;
    assert!(!scalar_evidence::value_definition(source, &forged));

    let min = source.node(saved.body);
    let Type::Fun(input, _) = &min.ty else {
        panic!("expected a callable minimum");
    };
    let mut forged = min.clone();
    forged.ty = Type::Fun(input.clone(), Box::new(Type::Prim(Prim::Z)));
    assert!(!scalar_evidence::numeric_reference(&forged, |_| true));

    let dense = Type::dense_array(Type::Prim(Prim::Z));
    let optional = Type::Optional(Box::new(Type::Prim(Prim::Z)));
    assert!(NativeKernelSite::passive_collection_signature(
        CoreOp::Max,
        &[&dense],
        &Type::dense_array(optional.clone()),
    ));
    assert!(!NativeKernelSite::passive_collection_signature(
        CoreOp::Max,
        &[&dense],
        &optional,
    ));
    assert!(!NativeKernelSite::passive_collection_signature(
        CoreOp::StdDev,
        &[&Type::Seq(Box::new(Type::Prim(Prim::S)))],
        &Type::Optional(Box::new(Type::Prim(Prim::R))),
    ));
}

#[test]
fn stored_numeric_reductions_require_num_on_the_retained_item() {
    let syntax = parser::parse(include_str!(
        "../../../../tests/fixtures/consummatio/constrained-reductions.flx"
    ))
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let saved = source
        .groups
        .iter()
        .flatten()
        .find(|def| {
            def.formals.is_empty()
                && !def.scheme.constraints.is_empty()
                && matches!(
                    source.node(def.body).kind,
                    ExprKind::Reference(Target::Builtin(CoreOp::Sum))
                )
        })
        .unwrap();
    assert!(scalar_evidence::value_definition(source, saved));
    let mut forged = saved.clone();
    forged.scheme.constraints[0].class = crate::types::Class::Ord;
    assert!(!scalar_evidence::value_definition(source, &forged));
}

const CONTEXTUAL_CLOSURE_STARTUP: &str = concat!(
    include_str!("../../../../tests/fixtures/consummatio/contextual-closure-initializers.flx"),
    "!^ =>\n    ! print \"before\"\n    ! print collection\n",
);

#[test]
fn contextual_closures_preserve_inherited_constructor_evidence_and_work() {
    for source in [
        include_str!("../../../../tests/fixtures/consummatio/contextual-closure-root.flx"),
        CONTEXTUAL_CLOSURE_STARTUP,
    ] {
        compare_instances(source, b"before\n2\n");
    }
}

#[test]
fn contextual_injection_rejects_a_foreign_constructor_slot() {
    let syntax = parser::parse(CONTEXTUAL_CLOSURE_STARTUP).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .expect("the closure must have a verified complete startup image");
    let site = image
        .sites
        .iter_mut()
        .find(|site| {
            matches!(site.callee,
            Callee::WitnessedContext(proof) if proof.operation == CoreOp::ContextPure)
        })
        .unwrap();
    let Callee::WitnessedContext(ref mut proof) = site.callee else {
        unreachable!()
    };
    proof.head ^= 1;
    assert!(verify::module(ir, &image).is_err());
}

pub(super) fn compare_instances(source: &str, expected: &[u8]) {
    let parsed = parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let mut expected_work = None;
        for backend in [
            ExecutionBackend::Hir,
            ExecutionBackend::Vm,
            ExecutionBackend::Vm,
        ] {
            let mut output = Vec::new();
            let (exit, metrics, logical) = backend
                .during(|| {
                    prepared.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                        true,
                    )
                })
                .unwrap_or_else(|error| panic!("{backend:?}: {error}"));
            assert_eq!(exit.status, 0);
            assert_eq!(output, expected);
            let work = logical.unwrap().work_units;
            if backend == ExecutionBackend::Hir {
                expected_work = Some(work);
            } else {
                assert_eq!(Some(work), expected_work);
                assert_eq!(metrics.hir_dispatches, 0);
                assert_eq!(metrics.hir_fallback_dispatches, 0);
                assert_eq!(metrics.hir_root_action_entries, 0);
            }
        }
        let work = expected_work.unwrap();
        assert!(work < 512);
        for cutoff in 1..=work + 1 {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let mut options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                options.resources.max_work = cutoff;
                let result = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                        )
                    })
                    .map(|exit| exit.status);
                (result, output)
            };
            assert_eq!(
                run(ExecutionBackend::Vm),
                run(ExecutionBackend::Hir),
                "optimize={optimize} cutoff={cutoff}"
            );
        }
    }
}

#[test]
fn generic_signature_instances_bind_repeated_variables_and_closed_record_labels() {
    use crate::types::Row;
    let variable = Type::Var(7);
    let z = Type::Prim(Prim::Z);
    let b = Type::Prim(Prim::B);
    let arrow = |a: Type, b: Type| Type::Fun(Box::new(a), Box::new(b));
    assert!(signature_instance(
        &arrow(variable.clone(), variable.clone()),
        &arrow(z.clone(), z.clone())
    ));
    assert!(!signature_instance(
        &arrow(variable.clone(), variable.clone()),
        &arrow(z.clone(), b.clone())
    ));
    assert!(!signature_instance(
        &arrow(b.clone(), z.clone()),
        &arrow(z.clone(), z.clone())
    ));
    let row = |fields| Type::Record(Row { fields, tail: None });
    let template = row(vec![
        ("first".into(), variable.clone()),
        ("second".into(), variable),
    ]);
    let reordered = row(vec![
        ("second".into(), z.clone()),
        ("first".into(), z.clone()),
    ]);
    assert!(signature_instance(&template, &reordered));
    let different = row(vec![("second".into(), b), ("first".into(), z)]);
    assert!(!signature_instance(&template, &different));
}

#[test]
fn generic_source_verifier_rejects_forged_template_scope_and_slots() {
    let parsed = parser::parse(SOURCE).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = lower::actions(ir).expect("complete generic image");
    verify::module(ir, &image).unwrap();
    let index = image
        .functions
        .iter()
        .position(|function| !function.variables.is_empty())
        .unwrap();
    for alteration in 0..4 {
        let mut changed = lower::actions(ir).unwrap();
        let function = &mut changed.functions[index];
        match alteration {
            0 => function.variables = Box::new([]),
            1 => function.variables = Box::new([u32::MAX]),
            2 => function.result = Ty::Variable(u32::MAX),
            3 => function.registers[0] = Ty::Variable(u32::MAX),
            _ => unreachable!(),
        }
        assert!(
            verify::module(ir, &changed).is_err(),
            "accepted forged generic metadata {alteration}"
        );
    }
    // Nested templates are checked against the source too; replacing one
    // with an unrelated variable must not grant a new evidence slot.
    let index = image
        .whole_types
        .iter()
        .position(|ty| ty.find_map(Type::variable_id).is_some())
        .unwrap();
    let mut changed = lower::actions(ir).unwrap();
    changed.whole_types[index] = Type::Seq(Box::new(Type::Var(u32::MAX)));
    assert!(verify::module(ir, &changed).is_err());
}

#[test]
fn staged_window_mapping_preserves_sequence_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/staged-window-mapping.flx"),
        b"[3 5 7 9]\n[3 7 5]\n[1 3 6]\n[6 5 3]\n[]\n[3 3]\n",
    );
}

#[test]
fn staged_window_mapping_rejects_forged_result_type() {
    let syntax = parser::parse(include_str!(
        "../../../../tests/fixtures/consummatio/staged-window-mapping.flx"
    ))
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let origin = source
        .arena
        .iter()
        .position(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::SequenceWindowMap), _)
            )
        })
        .map(ExprId)
        .unwrap();
    assert!(WindowMapSite::admit(source, origin).is_some());
    let mut forged = source.clone();
    forged.arena[origin.0].ty = Type::Seq(Box::new(Type::Prim(Prim::B)));
    assert!(WindowMapSite::admit(&forged, origin).is_none());
}

#[test]
fn sequence_products_preserve_flat_tuples_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/sequence-products.flx"),
        b"[(1, a, 0b) (2, b, 1b)]\n[(1, a, 0b) (1, b, 0b) (2, a, 0b) (2, b, 0b)]\n[(1, t, 1b)]\n[(1, t, 1b)]\n[]\n[(x, 1) (y, 2)]\n",
    );
}

#[test]
fn generic_sequence_kernels_preserve_types_and_work_across_instances() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/generic-sequence-kernels.flx"),
        b"[(1, t, 1b)]\n[(u, 2, 0b)]\n[(1, x, 1b) (1, y, 1b) (2, x, 1b) (2, y, 1b)]\n[[2 3] [3 4]]\n[[hi there]]\n?1 [b a]\n[2 4]\n",
    );
}

#[test]
fn polymorphic_startup_publishes_callables_once_for_distinct_instances() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/polymorphic-startup.flx"),
        b"[(1, a, 1b) (2, a, 1b)]\n[(a, 4, 0b)]\n[[1 2] [2 3]]\n[[a b]]\nok\n8\n",
    );
}

#[test]
fn polymorphic_aggregates_preserve_startup_values_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/polymorphic-aggregates.flx"),
        b"saved\n2\n(4, pair)\n(5, record)\n1\n1\n[[1 2] [2 3]]\n[[a b]]\n",
    );
}

#[test]
fn passive_contexts_preserve_first_failure_product_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/passive-contexts.flx"),
        b"(?1 4, ?1 (4, x))\n(?1 (), ?0)\n(err missing, ok 3)\n(?1 [1 2], ?0)\n(err inner, err first, ([2 4], [first second]))\n([[1 3] [1 4] [2 3] [2 4]], [1 2 3])\n([a b c], [one])\n",
    );
}

#[test]
fn passive_contexts_reject_forged_error_and_product_carriers() {
    let result = Type::Result(Box::new(Type::Prim(Prim::Z)), Box::new(Type::Prim(Prim::S)));
    let input = Type::Result(Box::new(result.clone()), Box::new(Type::Prim(Prim::B)));
    assert!(!crate::hir::NativeKernelSite::passive_collection_signature(
        CoreOp::ResJoin,
        &[&input],
        &result,
    ));

    let flat = Type::Seq(Box::new(Type::Prim(Prim::Z)));
    assert!(!crate::hir::NativeKernelSite::passive_collection_signature(
        CoreOp::SeqCollect,
        &[&flat],
        &flat,
    ));
}

#[test]
fn partial_contexts_select_one_callback_and_preserve_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/partial-contexts.flx"),
        b"(?1 9, ?1 2)\n(?1 3, ?0, ?0)\n(0, 5)\n(?1 2, ?0)\n(ok 5, err failure)\n(ok 5, err marked failure)\n",
    );
}

#[test]
fn partial_applicative_preserves_failure_precedence_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/partial-applicative.flx"),
        b"(?1 5, ?0, ?0)\n(ok 9, err function, err right)\n(?1 7, ?1 7)\n(?0, ?0)\n(ok 0, err left, err right)\n",
    );
}

#[test]
fn sequence_applicative_preserves_function_major_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/sequence-applicative.flx"),
        b"[3 5 4 8]\n([], [])\n[4 3 5 4]\n[4 5 5 6]\n([], [])\n",
    );
}

#[test]
fn sequence_traversal_preserves_choice_order_typed_stops_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/sequence-traversal.flx"),
        b"[[1 2] [1 12] [11 2] [11 12]]\n[[]]\n[[3] [13]]\n?1 [4 6]\nok [5 7]\n([], ?0, err stop)\n",
    );
}

#[test]
fn structural_traversal_preserves_shapes_effect_failures_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/native-structural-traversal.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/native-structural-traversal.stdout"),
    );
}

#[test]
fn witnessed_traversal_preserves_inherited_effects_and_repeat_forcing() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/witnessed-traversal.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/witnessed-traversal.stdout"),
    );
}

#[test]
fn scalar_math_and_polynomials_preserve_checked_results_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/scalar-math.flx"),
        b"(-3, 2, 1/2)\n(0, 3, 2)\n(720, 15, (8, 6), [2 2 3 5], 1b)\n(ok 2, err range, err range)\n(17, [2 6], [1 0 -1])\n[0]\n",
    );
}

#[test]
fn scalar_math_rejects_forged_operand_and_checked_outcome_types() {
    let real = Type::Prim(Prim::R);
    let integer = Type::Prim(Prim::Z);
    let wrong_result = Type::Result(Box::new(real.clone()), Box::new(integer.clone()));
    assert!(!crate::hir::NativeKernelSite::leaf_signature_domain(
        CoreOp::MathSin,
        &[&integer],
        &real,
        false,
    ));
    assert!(!crate::hir::NativeKernelSite::leaf_signature_domain(
        CoreOp::CheckedLn,
        &[&real],
        &wrong_result,
        false,
    ));
}

#[test]
fn lifted_math_preserves_broadcast_sequence_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/lifted-math.flx"),
        b"([4 2], [4 2])\n([4 5], [0 0], [])\narray [2 2] [0 4 3 5]\n(array [2 1] [4 5], array [1 2] [3 5])\n[6 24 120]\n",
    );
}

#[test]
fn lifted_math_rejects_forged_lift_plan_and_output_element() {
    let syntax = parser::parse("<< math\nvalue := math.gcd [-12z 18z] 8z\n").unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let source = prepared.hir();
    let origin = source.groups[0][0].body;
    let admit = |program: &HirProgram| {
        crate::hir::NativeKernelSite::admit_lifted_math(ExecutionIr::from_prepared(program), origin)
    };
    assert!(admit(source).is_some());
    let mut forged = source.clone();
    forged.arena[origin.0].lift_mode = Some(LiftMode::RightSequence);
    assert!(admit(&forged).is_none());
    forged.arena[origin.0].lift_mode = Some(LiftMode::LeftSequence);
    forged.arena[origin.0].ty = Type::Seq(Box::new(Type::Prim(Prim::Z)));
    assert!(admit(&forged).is_none());
}

#[test]
fn algebra_kernels_preserve_exact_and_complex_results_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/algebra-kernels.flx"),
        b"(ok 5, ok 5, ok 2)\n(ok array [2] [2 1], err singular)\n(array [2 2] [1 0 0 1], ok array [2 2] [2 0 0 3])\nok ok array [2] [2 3]\n(5, cx(2, -3))\n(ok cx(14, 0), ok array [1 1] [cx(-3, 4)], ok array [1 1] [cx(1, -2)])\nerr badshape\n",
    );
}

#[test]
fn algebra_kernels_reject_forged_numeric_carriers_and_error_types() {
    let real_matrix = Type::dense_array(Type::Prim(Prim::R));
    let bad_outcome = Type::Result(Box::new(Type::Prim(Prim::R)), Box::new(Type::Prim(Prim::S)));
    assert!(!crate::hir::NativeKernelSite::leaf_signature_domain(
        CoreOp::LinDet,
        &[&real_matrix],
        &bad_outcome,
        false,
    ));
    assert!(!crate::hir::NativeKernelSite::leaf_signature_domain(
        CoreOp::CxMake,
        &[&Type::Prim(Prim::R), &Type::Prim(Prim::Z)],
        &Type::Prim(Prim::Cx),
        false,
    ));
}

#[test]
fn statistics_preserve_exact_results_frequency_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/statistics.flx"),
        b"(?1 5/2, ?1 5/2, ?0)\n(?1 5/4, ?1 -5/4)\n(?1 17/10, ?1 5/2)\n([1 3 6 10], [3 5 7], [?0 ?0 ?1 1 ?1 2])\n([(b, 2) (a, 2) (c, 1)], [b a])\n",
    );
}

#[test]
fn statistics_reject_callable_keys_and_forged_result_types() {
    let integer = Type::Prim(Prim::Z);
    let callable = Type::Fun(Box::new(integer.clone()), Box::new(integer.clone()));
    let keys = Type::Seq(Box::new(callable));
    let values = Type::Seq(Box::new(integer.clone()));
    let wrong_mean = Type::Optional(Box::new(integer));
    assert!(!crate::hir::NativeKernelSite::leaf_signature_domain(
        CoreOp::StatMode,
        &[&keys],
        &keys,
        false,
    ));
    assert!(!crate::hir::NativeKernelSite::leaf_signature_domain(
        CoreOp::StatMean,
        &[&values],
        &wrong_mean,
        false,
    ));
}

#[test]
fn probability_preserves_ordered_failures_and_seeded_sampling_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/probability.flx"),
        b"err badparams\nok (ok 0.5, ok [0.5 0.5], err range, [2], 1b, 1b, [b a])\n",
    );
}

#[test]
fn probability_rejects_forged_opaque_carriers() {
    use crate::builtins::MathType;

    let unit = Type::Prim(Prim::Unit);
    let distribution = MathType::Distribution.instantiate(&unit).unwrap();
    let state = MathType::Rng.instantiate(&unit).unwrap();
    let output = MathType::RngRealResult.instantiate(&unit).unwrap();
    assert!(crate::hir::NativeKernelSite::leaf_signature_domain(
        CoreOp::RngSample,
        &[&state, &distribution],
        &output,
        false,
    ));
    assert!(!crate::hir::NativeKernelSite::leaf_signature_domain(
        CoreOp::RngSample,
        &[&distribution, &state],
        &output,
        false,
    ));
}

#[test]
fn regression_preserves_records_and_typed_failures() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/regression.flx"),
        b"ok (2, [2])\nerr badparams\nok (2, 2)\nok {stat := 0; p := 1; df := 2}\nerr badshape\n",
    );
}

#[test]
fn numerical_solvers_preserve_callback_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/numerical-solvers.flx"),
        b"(ok 1, ok 1)\n(ok 1, ok 1)\n(err badbracket, err singular)\n(err badparams, err badparams)\n",
    );
}

#[test]
fn numerical_references_preserve_samples_failures_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/numerical-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/numerical-references.stdout"),
    );
}

#[test]
fn authored_dense_forms_and_arithmetic_preserve_broadcast_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/authored-dense.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/authored-dense.stdout"),
    );
}

#[test]
fn spectral_references_preserve_callback_results_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/spectral-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/spectral-references.stdout"),
    );
}

#[test]
fn adaptive_sampling_preserves_work_and_rng_replay() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/adaptive-sampling.flx"),
        b"(ok -0.2, err budget)\nok ((3.5, 6.5), 1b, 1b)\nok err badparams\n",
    );
}

#[test]
fn household_values_preserve_unicode_work_and_typed_failures() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/household-values.flx"),
        "(STRASSE, écho, ?1 child, ?0)\n(a::b, 2)\n([é x], é, é)\n(ffi, ffi)\n(ok ?1 aa, ok ?0, err badpattern [)\n(ok 11016, ok 1969-12-31, err baddate 1900-02-29)\nday 1\n|   1.12|\n".as_bytes(),
    );
}

#[test]
fn household_values_verify_standard_error_identity() {
    let text = Type::Prim(Prim::S);
    let days = Type::Prim(Prim::Z);
    let id = crate::standard_errors::owner_id("dterr").unwrap();
    let signature = |id| {
        Type::Result(
            Box::new(days.clone()),
            Box::new(Type::Nominal(crate::types::NominalId {
                id,
                name: "dterr".to_owned(),
            })),
        )
    };
    assert!(crate::hir::NativeKernelSite::leaf_signature_domain(
        CoreOp::DtDays,
        &[&text],
        &signature(id),
        false,
    ));
    assert!(!crate::hir::NativeKernelSite::leaf_signature_domain(
        CoreOp::DtDays,
        &[&text],
        &signature(0),
        false,
    ));
}

#[test]
fn data_codecs_preserve_schema_order_and_typed_failures() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/data-codecs.flx"),
        b"ok {\"amount\":340282366920938463463374607431768211457,\"price\":12.50,\"tag\":null}\nerr invalidjson EOF while parsing an object at line 1 column 1\nok 1b\nerr rowerr 3\n",
    );
}

#[test]
fn data_codecs_reject_reordered_csv_layout_evidence() {
    use crate::hir::{ExecutionIr, NativeKernelSite, TableSchema};

    let parsed = parser::parse(include_str!(
        "../../../../tests/fixtures/consummatio/data-codecs.flx"
    ))
    .unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let mut source = prepared.hir().clone();
    let origin = source
        .arena
        .iter()
        .position(|node| {
            matches!(
                &node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::CsvDecode), _)
            )
        })
        .map(ExprId)
        .unwrap();
    assert!(NativeKernelSite::admit_leaf(ExecutionIr::from_prepared(&source), origin).is_some());
    let schema = source.arena[origin.0].table_schema.as_mut().unwrap();
    let TableSchema::Named(fields) = std::rc::Rc::make_mut(schema) else {
        unreachable!()
    };
    fields.swap(0, 1);
    assert!(NativeKernelSite::admit_leaf(ExecutionIr::from_prepared(&source), origin).is_none());
}

#[test]
fn numeric_reductions_preserve_lane_types_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/numeric-reductions.flx"),
        b"(?1 5/2, ?1 5/2, ?1 1, ?1 0, ?1 3/2)\n(?0, ?0, ?1 1)\n(array [2] [?1 3 ?1 8], array [2] [?1 1 ?1 5], array [2] [?0 ?0])\n(2.34, ok 2/3, err divzero)\n",
    );
}

#[test]
fn numeric_reductions_require_matching_optional_lanes() {
    use crate::hir::NativeKernelSite;
    let real = Type::Prim(Prim::R);
    let input = Type::dense_array(real.clone());
    let matching = Type::dense_array(Type::Optional(Box::new(real.clone())));
    let wrong = Type::dense_array(Type::Optional(Box::new(Type::Prim(Prim::Z))));
    assert!(NativeKernelSite::leaf_signature_domain(
        CoreOp::Min,
        &[&input],
        &matching,
        false
    ));
    assert!(!NativeKernelSite::leaf_signature_domain(
        CoreOp::Min,
        &[&input],
        &wrong,
        false
    ));
    assert!(!NativeKernelSite::leaf_signature_domain(
        CoreOp::Min,
        &[&input],
        &real,
        false
    ));
}

#[test]
fn structural_values_preserve_order_schema_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/structural-values.flx"),
        b"(b, [4 8], 0, [{label := a; score := 4} {label := b; score := 8}])\n([({label := a; score := 4}, {tag := x}) ({label := a; score := 4}, {tag := y}) ({label := b; score := 8}, {tag := x}) ({label := b; score := 8}, {tag := y})], 0)\n(#{3 : 9; 1 : 1; 2 : 4}, 3)\n(err missing, err again)\n",
    );
}

#[test]
fn action_applicatives_preserve_force_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/action-applicatives.flx"),
        b"ready\nfunction\n4\n5\n8\n8\n9\n2\n7\n9\n2\n7\n3\n1\n[3 1]\n7\n?1 7\nabsent\n?0\n6\nerr stop\n?1 [11 12]\n4\nok 5\n5\n6\nok [5 6]\narray [2] [5 6]\n11\n",
    );
}

#[test]
fn composed_action_applicatives_preserve_force_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/composed-action-applicatives.flx"),
        b"ok 5\nok 7\nok [11 12]\nerr stop\nok 5\nok 14\n?1 6\n?1 8\n?1 ?1 23\n?0\n?1 6\n?1 25\n",
    );
}

#[test]
fn action_references_preserve_partial_application_and_force_order() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/action-references.flx"),
        b"ready\n4\n5\n9\n2\n7\n9\n2\n7\n[3 1]\ntyped\nok 8\n?1 7\n",
    );
}

#[test]
fn grouped_summaries_preserve_callback_order_and_work_at_every_cutoff() {
    compare_instances(
        r#"
<< df
t := #: .{k:=["b" "a" "b"], x:=[2z 8z 4z], y:=[3z 9z 7z]}
counts(rows:#.{k:~a,x:z,y:z}):#.{key:~a,value:n} | hash ~a := df.countby &.k rows
value(r:.{k:s,x:z,y:z}):z := + (.x r) 1z
!^ =>
    saved := counts t
    ! print (.key saved, .value saved)
    ! print (.value (df.covby &.k &value &.y t))
"#,
        b"([b a], [2 1])\n[?1 2 ?1 0]\n",
    );
}

#[test]
fn eager_groups_and_query_aggregate_share_order_and_work_at_every_cutoff() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/eager-grouping.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/eager-grouping.stdout"),
    );
}

const OPEN_KEYED_ROWS: &str =
    include_str!("../../../../tests/fixtures/consummatio/open-keyed-rows.flx");

#[test]
fn attached_keys_preserve_rows_ties_join_multiplicity_and_work() {
    for (source, expected) in [
        (
            OPEN_KEYED_ROWS,
            include_bytes!("../../../../tests/fixtures/consummatio/open-keyed-rows.stdout")
                .as_slice(),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/attached-keyed-pipeline.flx"),
            include_bytes!("../../../../tests/fixtures/consummatio/attached-keyed-pipeline.stdout"),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/attached-keyed-join.flx"),
            include_bytes!("../../../../tests/fixtures/consummatio/attached-keyed-join.stdout"),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/attached-keyed-hole.flx"),
            include_bytes!("../../../../tests/fixtures/consummatio/attached-keyed-hole.stdout"),
        ),
    ] {
        compare_instances(source, expected);
    }
}

#[test]
fn keyed_startup_rechecks_lexical_classes_row_exclusions_and_projection_labels() {
    use crate::types::Class;

    let parsed = parser::parse(OPEN_KEYED_ROWS).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let source = ir.program();
    let image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    for class in [Class::Ord, Class::Hash] {
        let mut forged = source.clone();
        let scheme = &mut forged
            .groups
            .iter_mut()
            .flatten()
            .find(|def| {
                !def.scheme.row_lacks.is_empty()
                    && def
                        .scheme
                        .constraints
                        .iter()
                        .any(|entry| entry.class == class)
            })
            .unwrap()
            .scheme;
        for constraint in &mut scheme.constraints {
            if constraint.class == class {
                constraint.class = Class::Eq;
            }
        }
        assert!(verify::module(ExecutionIr::from_prepared(&forged), &image).is_err());
    }

    let mut forged = source.clone();
    let open = forged
        .groups
        .iter_mut()
        .flatten()
        .find(|def| !def.scheme.row_lacks.is_empty() && !def.scheme.constraints.is_empty())
        .unwrap();
    open.scheme.row_lacks.clear();
    assert!(verify::module(ExecutionIr::from_prepared(&forged), &image).is_err());

    let mut forged = source.clone();
    let key = forged
        .arena
        .iter_mut()
        .find(|node| {
            matches!(node.kind, ExprKind::Reference(Target::Projection(_)))
                && matches!(&node.ty, Type::Fun(row, _) if matches!(row.as_ref(), Type::Record(row) if row.tail.is_some()))
        })
        .unwrap();
    key.kind = ExprKind::Reference(Target::Projection("missing".into()));
    assert!(verify::module(ExecutionIr::from_prepared(&forged), &image).is_err());
}

const OPEN_KEYED_CALLABLES: &str =
    include_str!("../../../../tests/fixtures/consummatio/open-keyed-callables.flx");

#[test]
fn retained_open_record_callables_preserve_layout_effects_and_work() {
    for (source, expected) in [
        (
            OPEN_KEYED_CALLABLES,
            include_bytes!("../../../../tests/fixtures/consummatio/open-keyed-callables.stdout")
                .as_slice(),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/open-field-references.flx"),
            include_bytes!("../../../../tests/fixtures/consummatio/open-field-references.stdout"),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/open-optional-projections.flx"),
            include_bytes!(
                "../../../../tests/fixtures/consummatio/open-optional-projections.stdout"
            ),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/retained-projection-bundles.flx"),
            include_bytes!(
                "../../../../tests/fixtures/consummatio/retained-projection-bundles.stdout"
            ),
        ),
    ] {
        compare_instances(source, expected);
    }
}

#[test]
fn open_callable_initializer_rejects_unwitnessed_row_exclusions() {
    let parsed = parser::parse(OPEN_KEYED_CALLABLES).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let source = ir.program();
    let image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    for extra_field in [false, true] {
        let mut forged = source.clone();
        let open = forged
            .groups
            .iter_mut()
            .flatten()
            .find(|def| def.formals.is_empty() && !def.scheme.row_lacks.is_empty())
            .unwrap();
        let exclusions = open.scheme.row_lacks.values_mut().next().unwrap();
        if extra_field {
            exclusions.insert("missing".into());
        } else {
            exclusions.clear();
        }
        let changed = open.clone();
        assert!(!scalar_evidence::open_row_value(&forged, &changed));
        assert!(verify::module(ExecutionIr::from_prepared(&forged), &image).is_err());
    }
}

#[test]
fn sequence_and_table_window_references_preserve_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/window-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/window-references.stdout"),
    );
}

const SCOPED_CALLABLES: &str =
    include_str!("../../../../tests/fixtures/consummatio/scoped-callable-aliases.flx");

#[test]
fn scoped_callable_values_keep_their_capture_order_and_work() {
    for (source, expected) in [
        (
            SCOPED_CALLABLES,
            include_bytes!("../../../../tests/fixtures/consummatio/scoped-callable-aliases.stdout")
                .as_slice(),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/captured-window-reducers.flx"),
            include_bytes!(
                "../../../../tests/fixtures/consummatio/captured-window-reducers.stdout"
            ),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/eager-captured-callables.flx"),
            include_bytes!(
                "../../../../tests/fixtures/consummatio/eager-captured-callables.stdout"
            ),
        ),
    ] {
        compare_instances(source, expected);
    }
}

#[test]
fn verifier_requires_the_local_scheme_before_generalizing_a_capture() {
    let parsed = parser::parse(SCOPED_CALLABLES).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = lower::actions_with_seeded_choices(ir).expect("owned scoped callables");
    verify::module_with_seeded_choices(ir, &image).unwrap();

    let source = ir.program();
    let mut forged = source.clone();
    let local = forged
        .arena
        .iter_mut()
        .filter_map(|node| match &mut node.kind {
            ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } => Some(steps),
            _ => None,
        })
        .flatten()
        .find_map(|step| match step {
            Step::Define(def)
                if matches!(
                    source.node(def.body).kind,
                    ExprKind::Reference(Target::Builtin(CoreOp::Sum))
                ) =>
            {
                Some(def)
            }
            _ => None,
        })
        .unwrap();
    local.scheme.vars.clear();
    assert!(
        verify::module_with_seeded_choices(ExecutionIr::from_prepared(&forged), &image).is_err()
    );
}

const LEXICAL_CLOSURE_VALUES: &str =
    include_str!("../../../../tests/fixtures/consummatio/lexical-closure-values.flx");

#[test]
fn lexical_closure_matches_keep_eager_and_reached_effect_order() {
    compare_instances(
        LEXICAL_CLOSURE_VALUES,
        include_bytes!("../../../../tests/fixtures/consummatio/lexical-closure-values.stdout"),
    );
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/lexical-closure-record-effects.flx"),
        include_bytes!(
            "../../../../tests/fixtures/consummatio/lexical-closure-record-effects.stdout"
        ),
    );
}

#[test]
fn lexical_closure_match_keeps_the_reached_failure() {
    let source =
        include_str!("../../../../tests/fixtures/consummatio/lexical-closure-match-failure.flx");
    let parsed = parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend| {
            let mut output = Vec::new();
            let error = backend
                .during(|| {
                    prepared.run_with_host_options(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                    )
                })
                .unwrap_err();
            (output, error)
        };
        let hir = run(ExecutionBackend::Hir);
        assert_eq!(hir.0, b"before\n");
        assert_eq!(hir.1.start, source.find("?! never").unwrap());
        assert!(hir.1.message.contains("cannot unwrap ?0"));
        assert_eq!(run(ExecutionBackend::Vm), hir);
    }
}

#[test]
fn retained_closure_types_cannot_use_a_sibling_binder() {
    let parsed = parser::parse(LEXICAL_CLOSURE_VALUES).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let source = ir.program();
    let mut image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    let (tuple, closure) = source
        .arena
        .iter()
        .enumerate()
        .find_map(|(index, node)| match &node.kind {
            ExprKind::Tuple(items) => items
                .first()
                .copied()
                .filter(|&item| matches!(source.node(item).kind, ExprKind::Closure { .. }))
                .map(|item| (ExprId(index), item)),
            _ => None,
        })
        .unwrap();
    let own = template_variables(&source.node(closure).ty);
    let (foreign_body, foreign_variable) = source
        .arena
        .iter()
        .find_map(|node| {
            let ExprKind::Closure { body, .. } = node.kind else {
                return None;
            };
            template_variables(&node.ty)
                .into_iter()
                .find(|variable| !own.contains(variable))
                .map(|variable| (body, variable))
        })
        .unwrap();
    let accepts = |source| {
        evidence_scope::EvidenceScopes::derive(source, &captura::CapturaBindings::new(source, true))
            .unwrap()
            .local_value(tuple)
    };
    assert!(accepts(source));
    let mut forged = source.clone();
    let Type::Tuple(fields) = &mut forged.arena[tuple.0].ty else {
        unreachable!()
    };
    fields[1] = Type::Optional(Box::new(Type::Var(foreign_variable)));
    assert!(!accepts(&forged));
    assert!(verify::module(ExecutionIr::from_prepared(&forged), &image).is_err());

    let body = image
        .code
        .iter_mut()
        .find_map(|located| match &mut located.op {
            Instruction::Capture(Capture::Make { body, .. }) if located.source == closure => {
                Some(body)
            }
            _ => None,
        })
        .unwrap();
    *body = foreign_body;
    assert!(verify::module(ir, &image).is_err());
}

const EMPTY_OPTIONAL_VALUES: &str =
    include_str!("../../../../tests/fixtures/consummatio/empty-optional-values.flx");

#[test]
fn passive_values_keep_aliases_projection_and_partial_application_work() {
    for (source, expected) in [
        (
            EMPTY_OPTIONAL_VALUES,
            include_bytes!("../../../../tests/fixtures/consummatio/empty-optional-values.stdout")
                .as_slice(),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/empty-optional-projections.flx"),
            include_bytes!(
                "../../../../tests/fixtures/consummatio/empty-optional-projections.stdout"
            ),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/eager-residual-callables.flx"),
            include_bytes!(
                "../../../../tests/fixtures/consummatio/eager-residual-callables.stdout"
            ),
        ),
    ] {
        compare_instances(source, expected);
    }
}

#[test]
fn empty_optional_aliases_require_the_checked_producer() {
    let parsed = parser::parse(EMPTY_OPTIONAL_VALUES).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let source = ir.program();
    let first = source
        .groups
        .iter()
        .flatten()
        .find(|def| {
            matches!(
                source.node(def.body).kind,
                ExprKind::Call(Target::Builtin(CoreOp::Absent), _)
            )
        })
        .unwrap();
    let alias = source
        .groups
        .iter()
        .flatten()
        .find(|def| source.node(def.body).kind == ExprKind::Load(first.symbol))
        .unwrap()
        .body;
    let image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    let check = |source| {
        evidence_scope::EvidenceScopes::derive(source, &captura::CapturaBindings::new(source, true))
            .unwrap()
            .local_value(alias)
    };
    assert!(check(source));

    let mut forged = source.clone();
    forged.arena[first.body.0].evidence =
        Some(crate::core::operation::Operation::Builtin("?1".into()));
    assert!(!check(&forged));
    assert!(verify::module(ExecutionIr::from_prepared(&forged), &image).is_err());
}

#[test]
fn passive_templates_keep_eager_capture_and_selected_match_failures() {
    for (source, marker, output, message) in [
        (
            include_str!(
                "../../../../tests/fixtures/consummatio/compact-tacit-capture-failure.flx"
            ),
            "// 1z 0z",
            b"".as_slice(),
            "division by zero",
        ),
        (
            include_str!(
                "../../../../tests/fixtures/consummatio/offside-tacit-capture-failure.flx"
            ),
            "// 1 0",
            b"",
            "division by zero",
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/empty-optional-match-failure.flx"),
            "?! failed",
            b"before\n",
            "cannot unwrap ?0",
        ),
    ] {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                let mut stdout = Vec::new();
                let error = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut stdout,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                        )
                    })
                    .unwrap_err();
                (stdout, error)
            };
            let hir = run(ExecutionBackend::Hir);
            assert_eq!(hir.0, output);
            assert_eq!(hir.1.start, source.find(marker).unwrap());
            assert!(hir.1.message.contains(message));
            assert_eq!(run(ExecutionBackend::Vm), hir);
        }
    }
}

#[test]
fn terminal_references_preserve_nested_demand_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/terminal-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/terminal-references.stdout"),
    );
}

#[test]
fn abstract_query_plans_specialize_from_checked_rows_and_preserve_live_layouts() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/abstract-query-plans.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/abstract-query-plans.stdout"),
    );
}

#[test]
fn residual_query_plans_preserve_live_layouts_and_checked_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/residual-query-plans.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/residual-query-plans.stdout"),
    );
}

#[test]
fn residual_table_operations_preserve_live_layouts_and_checked_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/residual-table-operations.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/residual-table-operations.stdout"),
    );
}

#[test]
fn inherited_row_closures_preserve_query_results_and_checked_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/inherited-row-closures.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/inherited-row-closures.stdout"),
    );
}

#[test]
fn residual_table_materialization_preserves_source_schedule_and_layout() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/residual-table-materialization.flx"),
        include_bytes!(
            "../../../../tests/fixtures/consummatio/residual-table-materialization.stdout"
        ),
    );
}

#[test]
fn residual_callable_templates_specialize_fresh_and_retained_rows() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/residual-callable-templates.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/residual-callable-templates.stdout"),
    );
}

#[test]
fn residual_table_extension_preserves_live_and_checked_layouts() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/residual-table-extension.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/residual-table-extension.stdout"),
    );
}

#[test]
fn residual_extension_callables_bind_fresh_rows_and_column_types() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/residual-extension-callables.flx"),
        include_bytes!(
            "../../../../tests/fixtures/consummatio/residual-extension-callables.stdout"
        ),
    );
}

#[test]
fn residual_native_prefixes_retain_unspecialized_callables_and_saturate_later() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/residual-native-prefixes.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/residual-native-prefixes.stdout"),
    );
}

#[test]
fn inline_native_table_operands_preserve_authored_force_order_and_layouts() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/forced-native-table-inputs.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/forced-native-table-inputs.stdout"),
    );
}

#[test]
fn residual_slice_prefixes_retain_two_stages_until_table_saturation() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/residual-slice-prefixes.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/residual-slice-prefixes.stdout"),
    );
}

#[test]
fn native_table_saturation_faults_preserve_operand_effects() {
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/forced-native-table-fault.flx"),
        b"before\ncolumns\n<function>\ntable\n",
        "extension column length does not match table height",
    );
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/residual-slice-prefix-fault.flx"),
        b"before\nstart\nsize\n<function>\ntable\n",
        "slice start is one-based",
    );
}

#[test]
fn control_flow_preserves_record_and_table_layouts() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/control-record-layouts.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/control-record-layouts.stdout"),
    );
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/control-table-layouts.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/control-table-layouts.stdout"),
    );
}

#[test]
fn control_flow_preserves_skipped_and_selected_arm_faults() {
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/control-layout-fault.flx"),
        b"before\n{label := second; id := 2}\nselected\n",
        "division by zero",
    );
}

#[test]
fn absent_table_cells_preserve_named_positional_and_packed_layouts() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/absent-table-rows.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/absent-table-rows.stdout"),
    );
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/absent-table-columns.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/absent-table-columns.stdout"),
    );
}

#[test]
fn absent_table_cells_preserve_conditional_known_cell_faults() {
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/absent-table-cell-fault.flx"),
        b"before\nseed\n([(mark, ?n) (payload, ?~t2)], [1 2], [?1 7 ?0], 2)\nselected\n",
        "division by zero",
    );
}

#[test]
fn empty_table_materializers_preserve_named_and_positional_layouts() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/empty-table-materializers.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/empty-table-materializers.stdout"),
    );
}

#[test]
fn selected_table_operands_preserve_layouts_and_direct_rendering() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/selected-table-operands.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/selected-table-operands.stdout"),
    );
}

#[test]
fn returned_empty_extensions_preserve_deferred_layouts_and_direct_rendering() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/returned-empty-extensions.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/returned-empty-extensions.stdout"),
    );
}

#[test]
fn selected_table_producers_preserve_extent_and_argument_fault_order() {
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/selected-table-extent-fault.flx"),
        b"before\n([(note, s) (item, ?~t6) (mark, ?n)], [0 1 0], 1)\nselected\n",
        "record columns have unequal lengths",
    );
    compare_instance_failure(
        include_str!(
            "../../../../tests/fixtures/consummatio/returned-extension-selected-fault.flx"
        ),
        b"before\nsource\nselected\n",
        "division by zero",
    );
}

#[test]
fn recovered_table_operands_preserve_result_layout_and_failure_order() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/recovered-table-operands.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/recovered-table-operands.stdout"),
    );
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/recovered-table-handler-fault.flx"),
        b"before\n([(tag, s) (value, ~t7)], 0)\nselected\n",
        "division by zero",
    );
}

#[test]
fn authored_fallible_table_operands_preserve_local_raise_and_success_layouts() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/fallible-table-operands.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/fallible-table-operands.stdout"),
    );
}

#[test]
fn propagated_table_operands_keep_the_payload_and_failure_provenance() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/propagated-table-operands.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/propagated-table-operands.stdout"),
    );
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/propagated-table-payload-fault.flx"),
        b"before\nseed\n([(tag, s) (value, ~t16)], 0)\nselected\n",
        "division by zero",
    );
}

#[test]
fn exact_table_operands_admit_passive_reads_and_composed_nil_columns() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/passive-table-operand-reads.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/passive-table-operand-reads.stdout"),
    );
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/composed-nil-extension-columns.flx"),
        include_bytes!(
            "../../../../tests/fixtures/consummatio/composed-nil-extension-columns.stdout"
        ),
    );
}

#[test]
fn composed_query_mappers_profile_exact_layouts_and_keep_ordinary_routes() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/verified-query-mapper-chains.flx"),
        include_bytes!(
            "../../../../tests/fixtures/consummatio/verified-query-mapper-chains.stdout"
        ),
    );
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/shared-query-mapper-routes.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/shared-query-mapper-routes.stdout"),
    );
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/query-mapper-construction-fault.flx"),
        b"before\n",
        "division by zero",
    );
}

#[test]
fn live_query_filters_preserve_absent_cells_layouts_and_callback_faults() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/live-absent-query-filter.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/live-absent-query-filter.stdout"),
    );
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/live-absent-query-filter-fault.flx"),
        b"before\n([(id, z) (value, ?~t0)], 3)\ndemand\n",
        "division by zero",
    );
}

#[test]
fn whole_table_query_reshape_runs_on_verified_empty_sources() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/query-reshape-empty-inputs.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/query-reshape-empty-inputs.stdout"),
    );
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/symbolic-query-reshape-fault.flx"),
        b"before\n[(tag, s) (value, ~t0)]\nselected\n",
        "division by zero",
    );
}

#[test]
fn symbolic_query_profile_references_preserve_ordinary_and_exact_demands() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/symbolic-query-profile-reference.flx"),
        include_bytes!(
            "../../../../tests/fixtures/consummatio/symbolic-query-profile-reference.stdout"
        ),
    );
}

#[test]
fn exact_empty_query_mappers_preserve_layout_and_live_callback_faults() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/empty-query-mappers.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/empty-query-mappers.stdout"),
    );
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/empty-query-mapper-live-fault.flx"),
        b"before\n[(score, z)]\nlive\n",
        "division by zero",
    );
}

#[test]
fn tuple_symbolic_limits_preserve_bundle_order_and_layout() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/tuple-symbolic-query-limits.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/tuple-symbolic-query-limits.stdout"),
    );
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/tuple-symbolic-query-limit-fault.flx"),
        b"before\ncount\nsource\n",
        "division by zero",
    );
}

#[test]
fn nested_optional_empty_extensions_retain_only_the_witnesses_they_use() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/optional-empty-extension-columns.flx"),
        include_bytes!(
            "../../../../tests/fixtures/consummatio/optional-empty-extension-columns.stdout"
        ),
    );
}

#[test]
fn staged_symbolic_query_limits_preserve_the_prefix_and_count_fault_order() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/staged-symbolic-query-limit.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/staged-symbolic-query-limit.stdout"),
    );
    compare_instance_failure(
        include_str!(
            "../../../../tests/fixtures/consummatio/staged-symbolic-query-limit-fault.flx"
        ),
        b"before\n",
        "division by zero",
    );
}

#[test]
fn symbolic_query_plans_preserve_layouts_through_limits_and_references() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/symbolic-query-plans.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/symbolic-query-plans.stdout"),
    );
}

#[test]
fn symbolic_query_plans_preserve_limit_and_source_fault_order() {
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/symbolic-query-count-fault.flx"),
        b"before\nseed\n([(note, s) (payload, ~t0)], 0)\nselected\n",
        "cannot unwrap ?0",
    );
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/symbolic-query-source-fault.flx"),
        b"before\ncount\nsource\n",
        "division by zero",
    );
}

#[test]
fn symbolic_table_from_nil_preserves_named_and_positional_layouts() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/symbolic-table-from-nil.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/symbolic-table-from-nil.stdout"),
    );
}

#[test]
fn callback_free_empty_queries_preserve_layouts_through_aliases() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/empty-query-materialization.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/empty-query-materialization.stdout"),
    );
}

#[test]
fn empty_table_producer_arguments_are_evaluated_before_materialization() {
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/empty-table-producer-fault.flx"),
        b"before\nseed\napply\n",
        "division by zero",
    );
}

#[test]
fn empty_column_results_preserve_contextual_and_symbolic_schema() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/empty-column-result-types.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/empty-column-result-types.stdout"),
    );
}

#[test]
fn named_empty_column_producers_preserve_contextual_results_and_retained_layouts() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/empty-column-producers.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/empty-column-producers.stdout"),
    );
}

#[test]
fn retained_predicate_producers_preserve_bound_values_through_query_demand() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/retained-predicate-producers.flx"),
        include_bytes!(
            "../../../../tests/fixtures/consummatio/retained-predicate-producers.stdout"
        ),
    );
}

#[test]
fn retained_producer_faults_preserve_operand_and_demand_order() {
    compare_instance_failure(
        include_str!(
            "../../../../tests/fixtures/consummatio/empty-column-producer-argument-fault.flx"
        ),
        b"before\ntable\napply\n",
        "division by zero",
    );
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/empty-column-closure-fault.flx"),
        b"before\ntable\n<function>\napply\n",
        "extension column length does not match table height",
    );
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/retained-bound-filter-fault.flx"),
        b"before\nprefix argument\n<function>\n[(note, s) (id, z)]\ndemand\n",
        "division by zero",
    );
}

#[test]
fn retained_query_filters_use_authored_callbacks_at_demand() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/retained-query-filter.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/retained-query-filter.stdout"),
    );
}

#[test]
fn empty_column_and_retained_filter_faults_preserve_authored_order() {
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/empty-column-result-fault.flx"),
        b"before\ntable\nsaturate\n",
        "extension column length does not match table height",
    );
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/retained-query-filter-fault.flx"),
        b"before\n<function>\n[(note, s) (id, z)]\ndemand\n",
        "division by zero",
    );
}

#[test]
fn residual_optional_and_result_values_preserve_layout_and_laziness() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/residual-optional-results.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/residual-optional-results.stdout"),
    );
}

#[test]
fn mixed_table_values_preserve_independent_row_shapes_in_aggregates() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/mixed-table-carriers.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/mixed-table-carriers.stdout"),
    );
}

#[test]
fn residual_optional_unwrap_preserves_authored_absence_effects() {
    compare_instance_failure(
        include_str!("../../../../tests/fixtures/consummatio/residual-optional-fault.flx"),
        b"before\noperand\nunwrap\n",
        "cannot unwrap ?0",
    );
}

#[test]
fn residual_native_prefixes_cannot_claim_quantified_expansive_values() {
    for source in [
        r#"<< query
limit:n -> query[.{id:z, | ~r}] -> query[.{id:z, | ~r}] := &query.limit
claimed:query[.{id:z, | ~r}] -> query[.{id:z, | ~r}] := @ limit 1n
"#,
        r#"<< df
cross:#.{id:z, | ~r} -> #.{tag:s, | ~s} -> #(.{id:z, | ~r}, .{tag:s, | ~s}) := &df.cross
left := #[.{id := 1z}]
claimed:#.{tag:s, | ~s} -> #(.{id:z}, .{tag:s, | ~s}) := @ cross left
"#,
        r#"<< df
extend:.{label:[s]} -> #.{id:z, | ~r} -> #.{id:z,label:s, | ~r} := &df.extend
claimed:#.{id:z, | ~r} -> #.{id:z,label:s, | ~r} := @ extend .{label := ["one"]}
"#,
    ] {
        let syntax = parser::parse(source).unwrap();
        let error = prepare(&syntax, Mode::Script).unwrap_err();
        assert!(
            error.message.starts_with("E0200:") && error.message.contains("value restriction"),
            "{error:?}"
        );
    }
}

#[test]
fn residual_table_extension_forces_both_operands_before_the_length_fault() {
    for (source, expected) in [
        (
            include_str!(
                "../../../../tests/fixtures/consummatio/residual-table-extension-fault.flx"
            ),
            b"before\ncolumns\nsource\n".as_slice(),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/residual-native-prefix-fault.flx"),
            b"before\ncolumns\n<function>\nsource\n".as_slice(),
        ),
    ] {
        compare_instance_failure(
            source,
            expected,
            "extension column length does not match table height",
        );
    }
}

fn compare_instance_failure(source: &str, expected: &[u8], message: &str) {
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend| {
            let mut output = Vec::new();
            let error = backend
                .during(|| {
                    prepared.run_with_host_options(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                    )
                })
                .unwrap_err();
            (error, output)
        };
        let hir = run(ExecutionBackend::Hir);
        assert_eq!(hir.1, expected);
        assert!(hir.0.message.contains(message), "{:?}", hir.0);
        assert_eq!(run(ExecutionBackend::Vm), hir);
    }
}

#[test]
fn generic_stream_construction_preserves_deferred_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/generic-stream-construction.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/generic-stream-construction.stdout"),
    );
}

#[test]
fn deferred_plan_references_preserve_inert_construction_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/deferred-plan-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/deferred-plan-references.stdout"),
    );
}

#[test]
fn row_references_preserve_layout_work_and_nested_updates() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/row-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/row-references.stdout"),
    );
}

const NESTED_UPDATES: &str =
    include_str!("../../../../tests/fixtures/consummatio/nested-open-record-updates.flx");

#[test]
fn nested_update_callables_preserve_siblings_optional_absence_and_work() {
    for (source, expected) in [
        (
            NESTED_UPDATES,
            include_bytes!(
                "../../../../tests/fixtures/consummatio/nested-open-record-updates.stdout"
            )
            .as_slice(),
        ),
        (
            include_str!("../../../../tests/fixtures/consummatio/bundled-record-edits.flx"),
            include_bytes!("../../../../tests/fixtures/consummatio/bundled-record-edits.stdout"),
        ),
        (
            include_str!(
                "../../../../tests/fixtures/consummatio/nested-optional-record-updates.flx"
            ),
            include_bytes!(
                "../../../../tests/fixtures/consummatio/nested-optional-record-updates.stdout"
            ),
        ),
    ] {
        compare_instances(source, expected);
    }
}

#[test]
fn nested_update_verifier_rechecks_lens_links_and_tuple_bounds() {
    use super::super::NativeKernelSite;

    let parsed = parser::parse(NESTED_UPDATES).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let source = ir.program();
    let mut image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    let lens = image
        .sites
        .iter()
        .find_map(|site| match site.callee {
            Callee::Native(lens) if lens.operation == CoreOp::RecThen => Some(lens),
            _ => None,
        })
        .unwrap();
    let ExprKind::Call(_, operands) = &source.node(lens.origin).kind else {
        unreachable!();
    };
    let mut forged = source.clone();
    let Type::Applied(_, arguments) = &mut forged.arena[operands[1].0].ty else {
        panic!("composed lens operand");
    };
    let Type::Record(root) = &mut arguments[0] else {
        panic!("open record at the composed lens link");
    };
    root.fields[0].0 = "foreign".into();
    assert!(NativeKernelSite::admit_record_lens(
        ExecutionIr::from_prepared(&forged),
        lens.origin,
        true
    )
    .is_none());

    let width = image
        .code
        .iter_mut()
        .find_map(|loc| match &mut loc.op {
            Instruction::BeginTuple { width }
                if signature_variables(&source.node(loc.source).ty).len() >= 2 =>
            {
                Some(width)
            }
            _ => None,
        })
        .unwrap();
    *width -= 1;
    assert!(verify::module(ir, &image).is_err());
}

#[test]
fn failing_nested_update_keeps_the_first_authored_error() {
    let source =
        include_str!("../../../../tests/fixtures/consummatio/nested-record-update-failure.flx");
    let parsed = parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend| {
            let mut output = Vec::new();
            let error = backend
                .during(|| {
                    prepared.run_with_host_options(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                    )
                })
                .unwrap_err();
            (output, error)
        };
        let expected = run(ExecutionBackend::Hir);
        assert_eq!(expected.0, b"before\n");
        assert_eq!(expected.1.start, source.find("?! empty").unwrap());
        assert!(expected.1.message.contains("cannot unwrap ?0"));
        assert_eq!(run(ExecutionBackend::Vm), expected);
    }
}

#[test]
fn transport_references_preserve_nominal_values_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/transport-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/transport-references.stdout"),
    );
}

#[test]
fn stored_binds_and_traversals_preserve_callbacks_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/context-bind-traverse-references.flx"),
        include_bytes!(
            "../../../../tests/fixtures/consummatio/context-bind-traverse-references.stdout"
        ),
    );
}

#[test]
fn stored_applicatives_preserve_callback_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/context-application-references.flx"),
        include_bytes!(
            "../../../../tests/fixtures/consummatio/context-application-references.stdout"
        ),
    );
}

#[test]
fn authored_nominal_methods_preserve_fixed_arguments_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/nominal-methods.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/nominal-methods.stdout"),
    );
}

#[test]
fn authored_nominal_structures_preserve_stored_calls_and_work_cutoffs() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/nominal-structure-references.flx"),
        include_bytes!(
            "../../../../tests/fixtures/consummatio/nominal-structure-references.stdout"
        ),
    );
}

#[test]
fn constructor_polymorphic_structures_preserve_direct_and_stored_calls() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/polymorphic-structures.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/polymorphic-structures.stdout"),
    );
}

#[test]
fn authored_structures_preserve_ordered_nominal_effects() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/ordered-authored.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/ordered-authored.stdout"),
    );
}

#[test]
fn witnessed_method_references_preserve_action_forcing_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/witnessed-method-references.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/witnessed-method-references.stdout"),
    );
}

#[test]
fn witnessed_method_calls_preserve_callback_order_and_work() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/witnessed-method-calls.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/witnessed-method-calls.stdout"),
    );
}

#[test]
fn witnessed_composed_methods_preserve_force_order_and_short_circuiting() {
    compare_instances(
        include_str!("../../../../tests/fixtures/consummatio/witnessed-composed-methods.flx"),
        include_bytes!("../../../../tests/fixtures/consummatio/witnessed-composed-methods.stdout"),
    );
}

#[test]
fn table_window_columns_preserve_alignment_and_work_cutoffs() {
    compare_instances(
        r#"
<< df
rows := #: .{k:=["a" "a" "b"], position:=[?1 2z ?0 ?1 1z], amount:=[6z 2z 7z]}
!^ =>
    ! print (df.rank &.k &.position rows, df.lag 1n &.k &.position &.amount rows)
    ! print (df.rollmean 2n &.k &.position &.amount rows)
"#,
        b"([2 1 1], [?1 2 ?0 ?0])\n[?1 4 ?0 ?0]\n",
    );
}

#[test]
fn table_window_columns_preserve_callback_and_initial_validation_faults() {
    for (source, expected) in [
        (
            r#"
<< df
<< math
rows := #: .{id:=[1z 2z]}
partition(r:.{id:z}):r := (? =>
    = .id r 2z : math.sqrt -1r
    _ : 0r
)
value(r:.{id:z}):r := / 1r 0r
!^ =>
    ! print (df.lead 1n &partition &.id &value rows)
"#,
            "division by zero",
        ),
        (
            r#"
<< df
rows:#.{id:z} := #[]
!^ =>
    ! print (df.rollmean 0n &.id &.id &.id rows)
"#,
            "rolling window must be positive",
        ),
    ] {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let fault = |backend: ExecutionBackend| {
                let error = backend
                    .during(|| crate::run_source_with_options(source, options))
                    .unwrap_err();
                (error.structured().unwrap().primary, error.message)
            };
            let hir = fault(ExecutionBackend::Hir);
            assert!(hir.1.contains(expected), "{hir:?}");
            assert_eq!(fault(ExecutionBackend::Vm), hir);
        }
    }
}
