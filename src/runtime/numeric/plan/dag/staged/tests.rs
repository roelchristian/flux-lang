use super::{Region, Step, Unary};
use crate::hir::{CoreOp, ExprId, ExprKind, HirProgram, Target};
use crate::hir_eval::{
    run_measured_prevalidated, run_with_options, FsInput, ResourcePolicy, RuntimeOptions,
};

fn checked(source: &str) -> HirProgram {
    use crate::semantic::{self, Mode};
    let program = crate::parser::parse(source).unwrap();
    semantic::prepare(&program, Mode::Script)
        .unwrap()
        .hir()
        .clone()
}

fn find(program: &HirProgram, op: CoreOp) -> ExprId {
    ExprId(
        program
            .arena
            .iter()
            .rposition(|node| matches!(node.kind, ExprKind::Call(Target::Builtin(k), _) if k == op))
            .expect("checked kernel"),
    )
}

fn plan(program: &HirProgram, root: ExprId, limit: usize) -> Option<Region> {
    Region::admit(program, root, limit)
}

#[test]
fn admits_same_shape_direct_real_negation_and_boolean_not() {
    let program = checked("x := -: -: -: form [2n] [-0.0r 1r]\ny := ~ ~ form [2n] [0b 1b]");
    let negate = find(&program, CoreOp::Negate);
    assert_eq!(plan(&program, negate, 128).unwrap().stages.len(), 3);
    assert!(plan(&program, negate, 2).is_none());
    let not = find(&program, CoreOp::Not);
    assert_eq!(plan(&program, not, 128).unwrap().stages.len(), 2);
}

#[test]
fn excludes_partial_exact_indirect_and_scalar_expressions() {
    for (source, op) in [
        ("x := -: -: form [1n] [1z]", CoreOp::Negate),
        ("x := -: -: 1r", CoreOp::Negate),
        (
            "<< math\nx := math.sqrt math.sqrt form [1n] [4r]",
            CoreOp::Sqrt,
        ),
        (
            "n:array[r]->array[r] := &-:\nx := -: @ n (form [1n] [0r])",
            CoreOp::Negate,
        ),
    ] {
        let program = checked(source);
        assert!(plan(&program, find(&program, op), 128).is_none());
    }
}
#[test]
fn fused_unary_chain_does_not_move_work_or_depth_failures() {
    let program = checked("x := -: -: -: form [4n] [-0.0r 1r -2r 0.0r]\n!^ =>\n    ! print x");
    let mut passed = false;
    let mut failed = false;
    let mut compare = |limits: ResourcePolicy| {
        let attempt = |optimize| {
            run_with_options(
                &program,
                RuntimeOptions {
                    resources: limits,
                    optimize,
                },
            )
            .map(|output| output.stdout)
            .map_err(|error| {
                let diag = error.structured().unwrap();
                (diag.primary, diag.category, error.message)
            })
        };
        let generic = attempt(false);
        assert_eq!(attempt(true), generic, "{limits:?}");
        match generic {
            Ok(stdout) => {
                passed = true;
                assert_eq!(stdout, "array [4] [0 -1 2 -0]\n");
            }
            Err(_) => failed = true,
        }
    };
    for max_work in 1..70 {
        compare(ResourcePolicy {
            max_work,
            ..ResourcePolicy::default()
        });
    }
    for max_depth in 1..10 {
        compare(ResourcePolicy {
            max_depth,
            ..ResourcePolicy::default()
        });
    }
    assert!(passed && failed);
}

#[test]
fn validates_real_pipeline_and_literal_boolean_edges_only() {
    use crate::hir_eval::numeric::TotalRealUnary;
    let program = checked(
        r#"<< "math"
a := form [1n] [0r]
x := math.tanh math.atan math.cos math.sin | -: a
bits := form [1n] [1b]
y := || (&& (~ bits) 1b) 0b
z := && (~ bits) (/= (# bits) 0n)
"#,
    );
    let tanh = find(&program, CoreOp::MathTanh);
    let real = plan(&program, tanh, 128).unwrap();
    assert_eq!(
        real.stages
            .iter()
            .map(|stage| stage.step)
            .collect::<Vec<_>>(),
        [
            TotalRealUnary::Tanh,
            TotalRealUnary::Atan,
            TotalRealUnary::Cos,
            TotalRealUnary::Sin,
            TotalRealUnary::Abs,
            TotalRealUnary::Negate
        ]
        .map(|op| Step::Unary(Unary::Real(op)))
    );
    let or = find(&program, CoreOp::Or);
    let bools = plan(&program, or, 128).unwrap();
    assert_eq!(bools.stages.len(), 3);
    assert!(bools.boolean(false));
    assert!(!bools.boolean(true));
    assert!(plan(&program, find(&program, CoreOp::And), 128).is_none());

    assert!(plan(&program, tanh, 5).is_none());
    // Forge the HIR rather than mutating untrusted plan data: the private
    // checked region is now built directly from verified source edges.
    let mut wrong_edge = program.clone();
    let ExprKind::Call(_, args) = &mut wrong_edge.arena[tanh.0].kind else {
        panic!("expected checked stage")
    };
    args[0] = tanh;
    assert!(plan(&wrong_edge, tanh, 128).is_none());

    let mut wrong_evidence = program.clone();
    let negate = find(&program, CoreOp::Negate);
    wrong_evidence.arena[negate.0].evidence = None;
    assert!(plan(&wrong_evidence, tanh, 128).is_none());
}

#[test]
fn mixed_total_chains_preserve_strided_values_and_work_depth_faults() {
    let program = checked(
        r#"<< "math"
<< "arr"
raw := form [3n 2n] [-0.0r -1r 1.7976931348623157e308r 2r -5e-324r 3r]
real := |: (arr.sect [1n 1n] [3n 2n] raw)
flags := |: (form [3n 2n] [0b 1b 1b 0b 0b 1b])
!^ =>
    ! print ,. (math.tanh math.atan math.cos math.sin | -: real)
    ! print ,. (~ (&& (|| (~ flags) 0b) 1b))
"#,
    );
    let attempt = |optimize, resources| {
        run_with_options(
            &program,
            RuntimeOptions {
                resources,
                optimize,
            },
        )
        .map(|output| output.stdout)
        .map_err(|err| {
            let diag = err.structured().unwrap();
            (diag.primary, diag.category, err.message)
        })
    };
    let default = ResourcePolicy::default();
    let expected = attempt(false, default).expect("ordinary checked evaluation succeeds");
    assert_eq!(attempt(true, default).unwrap(), expected);
    assert!(expected.ends_with("[0b 1b 0b 1b 0b 1b]\n"));
    for max_work in 1..180 {
        let limits = ResourcePolicy {
            max_work,
            ..default
        };
        assert_eq!(attempt(true, limits), attempt(false, limits), "{limits:?}");
    }
    for max_depth in 1..20 {
        let limits = ResourcePolicy {
            max_depth,
            ..default
        };
        assert_eq!(attempt(true, limits), attempt(false, limits), "{limits:?}");
    }
}

#[test]
fn tight_tracked_memory_replays_without_repeating_effectful_leaf() {
    use crate::semantic::{self, Mode};

    // The tight budget admits the leaf but not the chain's 3 * len * sizeof(V)
    // headroom proof, so its stages must run normally without repeating the leaf.
    const N: usize = 64;
    let cells = ["-0.0r 2r"; N / 2].join(" ");
    let source = format!(
        r#"leaf := !^ =>
    ! print "once"
    form [{N}n] [{cells}]
!^ =>
    ! print (-: | -: (^? ! leaf))
"#
    );
    let parsed = crate::parser::parse(&source).unwrap();
    let checked = semantic::prepare(&parsed, Mode::Script).unwrap();
    let expected = format!("once\narray [{N}] [{}]\n", ["-0 -2"; N / 2].join(" "));
    let value_bytes = N * size_of::<crate::hir_eval::V>();
    let tight = value_bytes + 2048;
    assert!(tight < 3 * value_bytes);
    let measured = |max_memory| {
        let options = RuntimeOptions {
            resources: ResourcePolicy {
                max_memory,
                ..ResourcePolicy::default()
            },
            optimize: true,
        };
        let mut sink = Vec::new();
        let (output, metrics) = run_measured_prevalidated(
            checked.hir(),
            &mut FsInput,
            &mut std::io::empty(),
            &[],
            &mut sink,
            options,
        )
        .unwrap();
        assert_eq!(output.status, 0);
        assert_eq!(sink, expected.as_bytes());
        assert_eq!(metrics.plan_fused, 0, "this leaf cannot enter the DAG");
        metrics
    };
    let staged = measured(tight);
    let fused = measured(ResourcePolicy::default().max_memory);
    assert_eq!(staged.work_units, fused.work_units);
    // With headroom, the chain skips two packed intermediate allocations.
    assert_eq!(
        staged
            .tracked_alloc_bytes
            .checked_sub(fused.tracked_alloc_bytes),
        Some(2 * N * size_of::<f64>())
    );
}

#[test]
fn real_scalar_proof_is_total_without_losing_sign_or_rounding() {
    let source = r#"a := form [4n] [-0.0r 0.0r 1.7976931348623157e308r -5e-324r]
x := + (- (* (/ (:r a) -2r) -0.5r) 0r) -0.0r
!^ =>
    ! print x
"#;
    let program = checked(source);
    let root = find(&program, CoreOp::Add);
    let plan = plan(&program, root, 128).unwrap();
    assert_eq!(plan.stages.len(), 5);
    assert_eq!(
        (plan.real(-0.0).to_bits(), plan.real(0.0).to_bits()),
        ((-0.0_f64).to_bits(), 0)
    );
    assert!(plan.real(f64::MAX).is_finite());
    assert!(plan.real(-f64::MAX).is_finite());
    let mut wrong = program.clone();
    let ExprKind::Call(_, ref args) = wrong.arena[root.0].kind else {
        panic!("expected checked stage")
    };
    let literal = args[1];
    wrong.arena[literal.0].ty = crate::types::Type::Prim(crate::types::Prim::B);
    assert!(Region::admit(&wrong, root, 128).is_none());

    let attempt = |optimize, resources| {
        run_with_options(
            &program,
            RuntimeOptions {
                resources,
                optimize,
            },
        )
        .map(|out| out.stdout)
        .map_err(|error| (error.start, error.message))
    };
    let default = ResourcePolicy::default();
    assert_eq!(attempt(true, default), attempt(false, default));
    for max_work in 1..75 {
        let limits = ResourcePolicy {
            max_work,
            ..default
        };
        assert_eq!(attempt(true, limits), attempt(false, limits), "{limits:?}");
    }

    for (expr, op) in [
        ("+ (-: a) 1r", CoreOp::Add),
        ("* (-: a) 1.0000000000000002r", CoreOp::Mul),
        ("/ (-: a) -0.5r", CoreOp::Div),
        ("/ (-: a) -0.0r", CoreOp::Div),
        ("- (-: a) scalar", CoreOp::Sub),
        ("+ (-: a) (form [1n] [0r])", CoreOp::Add),
    ] {
        let program = checked(&format!("scalar := 0r\na := form [1n] [1r]\nx := {expr}"));
        assert!(
            Region::admit(&program, find(&program, op), 128).is_none(),
            "{expr}"
        );
    }
}

#[test]
fn evaluated_boundary_can_exceed_ready_graph_slot_limit() {
    // Rust test threads have less native stack than the CLI parser.
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            const COUNT: usize = 48;
            let stages = ["-:"; COUNT].join(" ");
            let source = format!("!^ =>\n    ! print ({stages} form [2n] [-0.0r 0.0r])\n");
            let program = checked(&source);
            let root = find(&program, CoreOp::Negate);
            let long = Region::admit(&program, root, COUNT).unwrap();
            assert_eq!(long.stages.len(), COUNT);
            assert_eq!(long.negation_parity(), Some(false));
            assert!(Region::admit(&program, root, COUNT - 1).is_none());
            for optimize in [false, true] {
                let output = run_with_options(
                    &program,
                    RuntimeOptions {
                        optimize,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(output.stdout, "array [2] [-0 0]\n");
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn controlled_execution_cancels_once_at_the_effectful_input() {
    use crate::hir_eval::{run_with_host_cancellation, CancellationToken};
    use std::io::{self, Write};
    struct CancellingOutput<'a> {
        token: &'a CancellationToken,
        seen: Vec<u8>,
    }
    impl Write for CancellingOutput<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.seen.extend_from_slice(bytes);
            if self.seen.ends_with(b"once\n") {
                self.token.cancel();
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let source = r#"leaf := !^ =>
    cells := form [2n] [1r 2r]
    ! print "once"
    cells
!^ =>
    ! print (-: | -: (^? ! leaf))
"#;
    let program = checked(source);
    let run = |optimize| {
        let token = CancellationToken::new();
        let mut sink = CancellingOutput {
            token: &token,
            seen: Vec::new(),
        };
        let error = run_with_host_cancellation(
            &program,
            &mut FsInput,
            &mut io::empty(),
            &[],
            &mut sink,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
            &token,
        )
        .unwrap_err();
        assert_eq!(sink.seen, b"once\n");
        assert!(token.is_cancelled());
        assert_eq!(error.message, "R0001: execution cancelled");
        assert!(source[error.start..].starts_with("! print"));
        error.start
    };
    // Both options must remain on the controlled reference schedule.
    assert_eq!(run(true), run(false));
}
