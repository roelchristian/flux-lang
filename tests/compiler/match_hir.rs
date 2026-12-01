use super::hir_validation::checked;
use flux_lang::{
    diagnostic::Category,
    hir::{self, ExprKind, ValuePatternKind},
    hir_eval,
};

#[test]
fn match_rejects_mutated_cross_arm_binder_before_execution() {
    let mut p = checked("! =>\n    (^ =>\n        n := (?= (?1 0z) =>\n            ?0 : 0z\n            ?1 x : x\n        )\n        ^? ! print n\n        ()\n    )");
    let (first, binding) = p
        .arena
        .iter()
        .find_map(|node| {
            let ExprKind::Match { arms, .. } = &node.kind else {
                return None;
            };
            let ValuePatternKind::Optional(Some(payload)) = &arms[1].pattern.kind else {
                unreachable!()
            };
            let ValuePatternKind::Bind(binding) = payload.kind else {
                unreachable!()
            };
            Some((arms[0].body, binding))
        })
        .unwrap();
    p.arena[first.0].kind = ExprKind::Load(binding);
    let mut output = Vec::new();
    let error = hir_eval::run_with_output(&p, &mut output).unwrap_err();
    assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
    assert!(error.message.contains("lexical owner"), "{}", error.message);
    assert!(output.is_empty());
}

#[test]
fn constructor_pattern_witness_has_checked_arity_and_stable_identity() {
    let mut p = checked(
        "boxx[~a] ::\n    | item ~a\nfirst(v:boxx[~a]):~a := (?= v =>\n    item x : x\n)\nread:boxx[z]->z := &first\n! =>\n    (^ =>\n        ^? ! print (@ read (item 41z))\n        ()\n    )",
    );
    assert_eq!(hir_eval::run(&p).unwrap().stdout, "41\n");
    let arm = p
        .arena
        .iter_mut()
        .find_map(|node| {
            let ExprKind::Match { arms, .. } = &mut node.kind else {
                return None;
            };
            arms.first_mut()
        })
        .unwrap();
    let ValuePatternKind::Constructor(_, fields) = &mut arm.pattern.kind else {
        panic!("expected constructor pattern");
    };
    fields.clear();
    let error = hir::validate(&p).unwrap_err();
    assert!(
        error.message.contains("match constructor arity"),
        "{}",
        error.message
    );
}

#[test]
fn callable_instances_project_numeric_types_through_generic_sums() {
    let p = checked(
        "boxx[~a] ::\n    | item ~a\ndoubled(v:boxx[~a]):~a | num ~a := (?= v =>\n    item x : + x x\n)\n! =>\n    (^ =>\n        ^? ! print (@ &doubled (item 1.20d), @ &doubled (item 7z))\n        ()\n    )",
    );
    assert_eq!(hir_eval::run(&p).unwrap().stdout, "(2.40, 14)\n");
}

#[test]
fn sequence_pattern_admission_rejects_malformed_shapes_and_bindings() {
    use flux_lang::types::Type;
    use hir::{Span, ValuePattern};
    let program = checked(
        "f(xs:[z]):[z] := (?= xs =>\n    [] : []\n    [x | tail] : tail\n)\n! =>\n    (^ =>\n        ^? ! print f [1z 2z]\n        ()\n    )",
    );
    assert_eq!(hir_eval::run(&program).unwrap().stdout, "[2]\n");
    let (id, subject) = program
        .arena
        .iter()
        .enumerate()
        .find_map(|(id, node)| match node.kind {
            ExprKind::Match { value, .. } => Some((id, value)),
            _ => None,
        })
        .unwrap();
    for (mutation, diagnostic) in [
        (0, "sequence pattern needs a sequence subject"),
        (1, "duplicate HIR binding"),
        (2, "sequence rest pattern"),
        (3, "sequence pattern prefix"),
    ] {
        let mut p = program.clone();
        if mutation == 0 {
            p.arena[subject.0].ty = Type::Prim(flux_lang::types::Prim::Z);
        } else {
            let ExprKind::Match { arms, .. } = &mut p.arena[id].kind else {
                unreachable!();
            };
            let ValuePatternKind::Sequence { prefix, rest } = &mut arms[1].pattern.kind else {
                unreachable!();
            };
            match mutation {
                1 => *rest = Some(Box::new(prefix[0].clone())),
                2 => rest.as_mut().unwrap().kind = ValuePatternKind::Unit,
                3 => prefix.resize(
                    65,
                    ValuePattern {
                        span: Span::default(),
                        kind: ValuePatternKind::Wildcard,
                    },
                ),
                _ => unreachable!(),
            }
        }
        let mut output = Vec::new();
        let error = hir_eval::run_with_output(&p, &mut output).unwrap_err();
        assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
        assert!(error.message.contains(diagnostic), "{}", error.message);
        assert!(output.is_empty());
    }
}

#[test]
fn admits_sequence_patterns_against_instantiated_sum_payloads_only() {
    use flux_lang::types::{Prim, Type};
    let mut program = checked(
        "packet[~a,~b] ::\n    | frame ~b ~a\nf(v:packet[[z],b]):z := (?= v =>\n    frame _ [] : 0z\n    frame _ [head | _] : head\n)\n! =>\n    (^ =>\n        ^? ! print f (frame 1b [17z])\n        ()\n    )",
    );
    assert_eq!(hir_eval::run(&program).unwrap().stdout, "17\n");
    let subject = program
        .arena
        .iter()
        .find_map(|node| match node.kind {
            ExprKind::Match { value, .. } => Some(value),
            _ => None,
        })
        .unwrap();
    let Type::Applied(_, args) = &mut program.arena[subject.0].ty else {
        panic!("expected instantiated nominal sum");
    };
    args[0] = Type::Prim(Prim::Z);
    let error = hir::validate(&program).unwrap_err();
    assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
    assert!(
        error
            .message
            .contains("sequence pattern needs a sequence subject"),
        "{}",
        error.message
    );
}

#[test]
fn sequence_pattern_admission_checks_the_enclosing_product_shape() {
    use flux_lang::types::{Prim, Type};
    let mut program = checked(
        r#"f(p:([z],b)):z := ?= p =>
    ([head | _], _) : head
    _ : 0z
!^ =>
    ! print f ([17z], 1b)
"#,
    );
    let subject = program
        .arena
        .iter()
        .find_map(|node| match node.kind {
            ExprKind::Match { value, .. } => Some(value),
            _ => None,
        })
        .unwrap();
    assert_eq!(hir_eval::run(&program).unwrap().stdout, "17\n");
    program.arena[subject.0].ty = Type::Prim(Prim::Z);
    let error = hir::validate(&program).unwrap_err();
    assert_eq!(error.structured().unwrap().category, Category::InvalidHir);
    assert!(
        error
            .message
            .contains("nested sequence pattern tuple subject"),
        "{}",
        error.message
    );
}
