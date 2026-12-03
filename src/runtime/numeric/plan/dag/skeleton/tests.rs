use super::*;
use crate::{
    hir::{CoreOp, ExprKind, Literal, Target},
    hir_eval::{run_with_options, ResourcePolicy, RuntimeOptions},
    semantic::{prepare, Mode},
};

fn checked(source: &str) -> HirProgram {
    let parsed = crate::parser::parse(source).unwrap();
    prepare(&parsed, Mode::Script).unwrap().hir().clone()
}

fn inspect(p: &HirProgram, root: ExprId) -> Option<(usize, usize)> {
    describe_pure(ExecutionIr::admit(p).unwrap(), root)
}

fn call(p: &HirProgram, op: CoreOp) -> ExprId {
    ExprId(
        p.arena
            .iter()
            .rposition(|node| matches!(node.kind, ExprKind::Call(Target::Builtin(actual), _) if actual == op))
            .expect("checked call"),
    )
}

const PURE: &str = "\
left := form [2n] [1r 2r]
right := form [2n] [2r 1r]
answer := <= (-: left) right
";

#[test]
fn packed_metadata_binds_exact_ordered_windows_and_representation() {
    use super::super::kernel::Binary;
    let p = checked(PURE);
    let root = call(&p, CoreOp::Le);
    let mut tape = Tape::build(&p, root).unwrap();
    assert_eq!(tape, Tape::build(&p, root).unwrap());
    assert_eq!(inspect(&p, root), Some((4, 3)));
    let report = super::super::super::describe(ExecutionIr::admit(&p).unwrap());
    assert!(report
        .contains("verified pure occurrence tape: 4 nodes, 3 operand links (inspection only)"));
    assert_eq!(tape.verify(&p, root), Some(()));
    assert_eq!(tape.links, [Slot(0), Slot(1), Slot(2)]);
    assert_eq!(tape.stages[3].operands, Window { first: 1, width: 2 });
    assert_eq!(tape.stages[3].domain, Domain::Bool);
    assert_eq!(tape.stages[3].lift, Some(LiftMode::ArrayPair));

    tape.links.swap(1, 2);
    assert_eq!(tape.verify(&p, root), None, "swapped authored operands");
    tape.links.swap(1, 2);
    tape.links.push(Slot(1));
    assert_eq!(tape.verify(&p, root), None, "unused operand link");
    tape.links.pop();

    let original = tape.stages[3];
    let Source::Binary(_, left, right) = original.source else {
        panic!("expected a comparison with two children");
    };
    for counterfeit in [
        Stage {
            origin: left,
            ..original
        },
        Stage {
            source: Source::Binary(Binary::Compare(CoreOp::Gt), left, right),
            ..original
        },
        Stage {
            domain: Domain::Real,
            ..original
        },
        Stage {
            dense: false,
            ..original
        },
        Stage {
            lift: Some(LiftMode::LeftArray),
            ..original
        },
        Stage {
            operands: Window { first: 0, width: 2 },
            ..original
        },
        Stage {
            operands: Window { first: 1, width: 1 },
            ..original
        },
    ] {
        tape.stages[3] = counterfeit;
        assert_eq!(tape.verify(&p, root), None, "{counterfeit:?}");
    }
    tape.stages[3] = original;
    assert_eq!(tape.verify(&p, root), Some(()));
    assert_eq!(tape.verify(&p, left), None, "mismatched root");
}

#[test]
fn packed_metadata_budgets_occurrences_and_excludes_opaque_callbacks() {
    // Use a balanced source so the parser's native stack guard is
    // independent of the tape occurrence bound being exercised.
    let tree = (0..4).fold("a".to_owned(), |child, _| format!("(+ {child} {child})"));
    assert_eq!((1 << 5) - 1, LIMIT - 1);
    for (wrappers, admitted) in [(1, true), (2, false)] {
        let result = (0..wrappers).fold(tree.clone(), |child, _| format!("(-: {child})"));
        let p = checked(&format!("a := form [2n] [1r 2r]\nresult := {result}"));
        let tape = inspect(&p, call(&p, CoreOp::Negate));
        assert_eq!(tape, admitted.then_some((LIMIT, LIMIT - 1)));
    }

    let p = checked(
        r#"negate(x:r):r := -: x
values := form [2n] [1r 2r]
result := <= (@: negate values) values
"#,
    );
    assert_eq!(inspect(&p, call(&p, CoreOp::Le)), None);
    let p = checked(
        r#"first(x:array[r]):array[r] := -: x
values := form [2n] [1r 2r]
result := <= (-: (first values)) values
"#,
    );
    assert_eq!(inspect(&p, call(&p, CoreOp::Le)), None);

    let p = checked("a := form [2n] [1r 2r]\nx := <= (-: a) a");
    let tape = Tape::build(&p, call(&p, CoreOp::Le)).unwrap();
    let [a, b] = tape
        .stages
        .iter()
        .filter_map(|stage| matches!(stage.source, Source::Load(_)).then_some(stage))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(a.source, b.source);
    assert_ne!(a.origin, b.origin);
}

#[test]
fn packed_metadata_leaves_literal_decoding_at_the_execution_boundary() {
    let mut p = checked("real := 2.0r");
    let id = ExprId(0);
    assert!(matches!(p.node(id).kind, ExprKind::Literal(_)));
    p.arena[id.0].kind = ExprKind::Literal(Literal::Numeric("1e999r".into()));
    // An atom can be represented on the metadata tape while its runtime
    // payload cannot be used as a finite packed value.
    assert_eq!(kernel::source_meta(&p, id), Some(Source::Literal(())));
    assert_eq!(kernel::source(&p, id), None);
}

#[test]
fn packed_metadata_does_not_certify_runtime_fuel_or_first_fault() {
    let source = r#"a := form [2n] [1r 1.7976931348623157e308r]
b := form [2n] [1.7976931348623157e308r 1.7976931348623157e308r]
c := form [2n] [0r 1r]
!^ =>
    ! print (+ (+ a b) (/ b c))
"#;
    let p = checked(source);
    assert_eq!(inspect(&p, call(&p, CoreOp::Add)), Some((7, 6)));
    let execute = |optimize, max_work| {
        run_with_options(
            &p,
            RuntimeOptions {
                optimize,
                resources: ResourcePolicy {
                    max_work,
                    ..ResourcePolicy::default()
                },
            },
        )
        .unwrap_err()
    };

    // The earlier authored addition overflows even though the planner can
    // discover a later division-by-zero in an earlier lane.
    let ordinary = execute(false, ResourcePolicy::default().max_work);
    let span = ordinary.structured().unwrap().primary;
    assert_eq!(&source[span.start..span.end], "(+ a b)");
    assert!(ordinary.message.contains("nonfinite real result"));
    assert_eq!(execute(true, ResourcePolicy::default().max_work), ordinary);

    let mut observed_budget_failure = false;
    for fuel in 1..80 {
        let reference = execute(false, fuel);
        observed_budget_failure |= reference.message.contains("execution limit exhausted");
        assert_eq!(execute(true, fuel), reference, "fuel = {fuel}");
    }
    assert!(observed_budget_failure);
}
