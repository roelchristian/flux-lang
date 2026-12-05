//! Closed value representation follows compiler admission. Compact offsets
//! remain hints and construction counts retain their exact source width.
use super::*;
use crate::{
    parser,
    semantic::{prepare, Mode},
    ExecutionBackend, FsInput, RuntimeOptions,
};

fn record_source(width: usize, long_label: bool) -> (String, String) {
    let names: Vec<_> = (0..width)
        .map(|index| {
            if long_label {
                "x".repeat(129)
            } else {
                format!("f{index}")
            }
        })
        .collect();
    let annotation = names
        .iter()
        .map(|name| format!("{name}:z"))
        .collect::<Vec<_>>()
        .join(",");
    let literal = names
        .iter()
        .enumerate()
        .rev()
        .map(|(index, name)| format!("{name} := {index}z"))
        .collect::<Vec<_>>()
        .join(",");
    let rendered = names
        .iter()
        .enumerate()
        .rev()
        .map(|(index, name)| format!("{name} := {index}"))
        .collect::<Vec<_>>()
        .join("; ");
    let target = &names[width - 1];
    let source = format!(
        "id(x:~a):~a := x\nfactory(seed:~a):z -> ~a := \\unused -> seed\npick(row:.{{{annotation}}}):z := .{target} row\n!^ =>\n    original := .{{{literal}}}\n    saved := @ (factory (id original)) 0z\n    ! print (@ &pick saved)\n    ! print (@: &pick [saved])\n    ! print (id saved)\n"
    );
    (
        source,
        format!("{}\n[{}]\n{{{rendered}}}\n", width - 1, width - 1),
    )
}

fn tuple_source(width: usize) -> String {
    let items = (0..width)
        .map(|index| format!("{index}z"))
        .collect::<Vec<_>>()
        .join(",");
    format!("id(x:~a):~a := x\n!^ =>\n    ! print \"before\"\n    stored := id ({items})\n    ! print (.{width} stored)\n")
}

fn compare(source: &str, expected: &str) {
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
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
                            ..Default::default()
                        },
                        true,
                    )
                })
                .unwrap_or_else(|error| panic!("{backend:?}: {error}: {source}"));
            assert_eq!(exit.status, 0);
            assert_eq!(output, expected.as_bytes());
            let work = logical.unwrap().work_units;
            if backend == ExecutionBackend::Hir {
                expected_work = Some(work);
            } else {
                assert_eq!(Some(work), expected_work);
                assert_eq!(
                    metrics.hir_dispatches
                        + metrics.hir_fallback_dispatches
                        + metrics.hir_root_action_entries,
                    0
                );
            }
        }
    }
}

#[test]
fn closed_data_owns_wide_reordered_rows_long_labels_and_three_hundred_tuple_items() {
    for (width, long_label) in [(33, false), (300, false), (1, true)] {
        let (source, expected) = record_source(width, long_label);
        compare(&source, &expected);
    }
    compare(&tuple_source(300), "before\n299\n");
}

#[test]
fn closed_data_owns_deep_and_large_node_types_with_shallow_authored_steps() {
    for depth in [13, 100] {
        let mut source = "id(x:~a):~a := x\n!^ =>\n    v0 := 7z\n".to_owned();
        for at in 1..=depth {
            source.push_str(&format!("    v{at} := (0z,v{})\n", at - 1));
        }
        source.push_str(&format!("    u0 := id v{depth}\n"));
        for at in 1..=depth {
            source.push_str(&format!("    u{at} := .2 u{}\n", at - 1));
        }
        source.push_str(&format!("    ! print u{depth}\n"));
        compare(&source, "7\n");
    }
    let mut source = "id(x:~a):~a := x\n!^ =>\n    v0 := 7z\n".to_owned();
    for at in 1..=9 {
        source.push_str(&format!("    v{at} := (v{},v{})\n", at - 1, at - 1));
    }
    source.push_str("    u0 := id v9\n");
    for at in 1..=9 {
        source.push_str(&format!("    u{at} := .2 u{}\n", at - 1));
    }
    source.push_str("    ! print u9\n");
    compare(&source, "7\n");
}

#[test]
fn closed_data_rejects_forged_wide_tuple_counts_projection_hints_and_source_owners() {
    let source = tuple_source(300);
    let syntax = parser::parse(&source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = lower::actions(ir).unwrap();
    verify::module(ir, &image).unwrap();
    let at = image
        .code
        .iter()
        .position(|at| matches!(at.op, Instruction::BeginTuple { width: 300 }))
        .unwrap();
    for width in [44, 299, 301, u16::MAX] {
        let mut forged = lower::actions(ir).unwrap();
        forged.code[at].op = Instruction::BeginTuple { width };
        assert!(verify::module(ir, &forged).is_err());
    }
    let (source, _) = record_source(300, false);
    let syntax = parser::parse(&source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = lower::actions(ir).unwrap();
    verify::module(ir, &image).unwrap();
    let at = image
        .code
        .iter()
        .position(|at| {
            matches!(
                at.op,
                Instruction::Project {
                    field_slot: u8::MAX,
                    ..
                }
            )
        })
        .unwrap();
    let Instruction::Project { dest, operand, .. } = image.code[at].op else {
        unreachable!()
    };
    for field_slot in [0, 43, 254] {
        let mut forged = lower::actions(ir).unwrap();
        forged.code[at].op = Instruction::Project {
            dest,
            operand,
            field_slot,
        };
        assert!(verify::module(ir, &forged).is_err());
    }
    let mut forged = lower::actions(ir).unwrap();
    forged.code[at].source = ir.program().entry.unwrap();
    assert!(verify::module(ir, &forged).is_err());
}

#[test]
fn closed_data_keeps_shared_complexity_and_evidence_restrictions() {
    use crate::types::{ConstructorHead, Row};
    let z = Type::Prim(Prim::Z);
    for width in [33, 300, 16_383] {
        assert!(structural_type(&Type::Tuple(vec![z.clone(); width])));
    }
    assert!(!structural_type(&Type::Tuple(vec![z.clone(); 16_384])));
    let deep = |depth| (0..depth).fold(z.clone(), |item, _| Type::Tuple(vec![item]));
    for depth in [13, 100, 128] {
        assert!(structural_type(&deep(depth)));
    }
    assert!(!structural_type(&deep(129)));
    let row = Type::Record(Row {
        fields: vec![("x".into(), z.clone())],
        tail: None,
    });
    let lifted = |ty, depth| (0..depth).fold(ty, |item, _| Type::Seq(Box::new(item)));
    assert_eq!(
        structural_projection(
            None,
            &lifted(row.clone(), 127),
            "x",
            &lifted(z.clone(), 127),
            false
        ),
        Some(0)
    );
    assert_eq!(
        structural_projection(None, &lifted(row, 128), "x", &lifted(z.clone(), 128), false),
        None
    );
    assert!(!structural_type(&Type::Record(Row {
        fields: vec![("x".repeat(129), z.clone())],
        tail: Some(7)
    })));
    assert!(!structural_value_type(&Type::Var(7), true));
    assert!(!structural_value_type(
        &Type::Constructor(Box::new(ConstructorHead::Seq)),
        true
    ));
    assert!(!structural_value_type(&Type::Action(Box::new(z)), false));
}

#[test]
fn closed_data_bounds_the_entire_raw_callable_before_collecting_template_variables() {
    let z = Type::Prim(Prim::Z);
    let child = Type::Tuple(vec![z.clone(); 8191]);
    assert!(structural_type(&child));
    let declared = Type::Fun(Box::new(child.clone()), Box::new(child.clone()));
    assert!(!crate::types::admissible_owned_type(&declared));
    assert!(island_signature(&declared, 1, true, |_| Some(Ty::Whole(0))).is_none());
    let admitted = Type::Fun(
        Box::new(child.clone()),
        Box::new(Type::Tuple(vec![z; 8190])),
    );
    assert!(crate::types::admissible_owned_type(&admitted));
    assert!(island_signature(&admitted, 1, true, |_| Some(Ty::Whole(0))).is_some());

    let syntax = parser::parse("id(x:z):z := x\n").unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let mut raw = prepared.hir().clone();
    let body = raw.groups[0][0].body;
    raw.groups[0][0].scheme.ty = declared;
    raw.arena[body.0].ty = child;
    let ir = ExecutionIr::admit(&raw).expect("structurally consistent raw HIR");
    assert!(lower::islands(ir).is_none());
}

const WIDE_ARITY: &str = include_str!("../../../../tests/fixtures/consummatio/wide-arity.flx");

#[test]
fn closed_data_owns_seventy_formals_forwarding_and_reusable_long_partial_prefixes() {
    compare(WIDE_ARITY, "69\n69\n71\n69\n");
    let declaration = format!("{}\n", WIDE_ARITY.lines().next().unwrap());
    let syntax = parser::parse(&declaration).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = lower::module(ir).expect("closed scalar representation uses checked actual arity");
    verify::module(ir, &image).unwrap();
    assert_eq!(image.functions[0].arity, 70);
}

#[test]
fn closed_data_rejects_forged_wide_arity_and_operand_windows() {
    let syntax = parser::parse(WIDE_ARITY).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = lower::actions(ir).unwrap();
    verify::module(ir, &image).unwrap();
    let target = image
        .functions
        .iter()
        .position(|function| function.arity == 70)
        .unwrap();
    for arity in [63, 69, 71, u16::MAX] {
        let mut forged = lower::actions(ir).unwrap();
        forged.functions[target].arity = arity;
        assert!(verify::module(ir, &forged).is_err());
    }
    let call = image
        .sites
        .iter()
        .position(|site| {
            matches!(site.callee, Callee::Direct(function) if function.0 as usize == target)
                && site.operands.len() == 70
        })
        .unwrap();
    for width in [63, 69, 71, u16::MAX] {
        let mut forged = lower::actions(ir).unwrap();
        forged.sites[call].operands.width = width;
        assert!(verify::module(ir, &forged).is_err());
    }
    let z = Type::Prim(Prim::Z);
    let signature = |arity| {
        (0..arity).fold(z.clone(), |result, _| {
            Type::Fun(Box::new(z.clone()), Box::new(result))
        })
    };
    assert!(callable_type(&signature(128)));
    assert!(island_signature(&signature(128), 128, true, |_| None).is_some());
    assert!(!callable_type(&signature(129)));
    assert!(island_signature(&signature(129), 129, true, |_| None).is_none());
    assert!(island_signature(&signature(1), usize::from(u16::MAX) + 1, true, |_| None).is_none());
}
