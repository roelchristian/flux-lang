//! Check admitted Flux source, not merely the scalar lane registry.
use super::{cli, packed, program, root};
use crate::{
    hir::{CoreOp, ExprKind, Span},
    hir_eval::{
        cancellation::during_poll_countdown, run_measured_prevalidated, run_with_host_cancellation,
        with_registrum, CancellationToken, ResourcePolicy, RuntimeOptions, V,
    },
    FsInput,
};

#[test]
fn gaussian_fuses_one_packed_result_and_debits_exact_work() {
    let source = include_str!("../../../../../tests/fixtures/numerical/gaussian.flx");
    let p = program(source);
    let signal = root(&p, CoreOp::Mul);
    let x = packed(&[8192], &[0.0; 8192]);
    let scalar = V::Real(std::f64::consts::TAU);
    let ExprKind::Call(_, branches) = &p.node(signal).kind else {
        unreachable!();
    };
    let ExprKind::Call(_, right) = &p.node(branches[1]).kind else {
        unreachable!();
    };
    let ExprKind::Call(_, product) = &p.node(right[0]).kind else {
        unreachable!();
    };
    let ExprKind::Load(omega) = p.node(product[0]).kind else {
        unreachable!();
    };
    let lookup = |symbol| Some(if symbol == omega { &scalar } else { &x });
    let plan = super::super::proof::Candidate::new(&p, signal, lookup)
        .expect("lower the whole Gaussian, not just its arithmetic prefix");
    assert!(plan.validate(&p, signal, 100_000, 1, 12, lookup).is_some());

    let run = |optimize| {
        let mut output = Vec::new();
        let (_, metrics) = with_registrum(false, || {
            run_measured_prevalidated(
                &p,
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
        .unwrap();
        (output, metrics)
    };
    let (reference, ordinary) = run(false);
    let (fast, optimized) = run(true);
    assert_eq!(fast, reference);
    assert_eq!(ordinary.work_units, optimized.work_units);
    assert_eq!(ordinary.plan_fused, 0);
    assert_eq!(
        (
            optimized.plan_fused,
            optimized.plan_replayed,
            optimized.fused_output_cells
        ),
        (1, 0, 8192)
    );
    assert!(ordinary.tracked_alloc_bytes > optimized.tracked_alloc_bytes + 5 * 8192 * 8);
    assert!(ordinary.tracked_peak_bytes > optimized.tracked_peak_bytes);
    println!("Gaussian reference: {ordinary:?}; packed: {optimized:?}");
}

#[test]
fn ready_checked_math_handles_broadcast_and_preserves_signed_zero() {
    use super::super::{execute, proof::Candidate, Attempt};
    let p = program(
        r#"<< "math"
a := form [2n 1n] [-0.0r 0.0r]
b := form [1n 3n] [0r 1r 2r]
value := math.sin (* (math.sqrt (math.log1p a)) (math.exp b))
"#,
    );
    let id = root(&p, CoreOp::MathSin);
    let inputs = super::loaded(
        &p,
        packed(&[2, 1], &[-0.0, 0.0]),
        packed(&[1, 3], &[0.0, 1.0, 2.0]),
    );
    let lookup = |symbol| inputs.get(&symbol);
    let plan = Candidate::new(&p, id, lookup).expect("supported checked lane kernels");
    // Broadcast only ready leaves; these two narrower computed branches
    // would have to run more than their admitted number of times.
    assert!(plan.validate(&p, id, 1000, 1, 8, lookup).is_none());

    let p = program(
        r#"<< "math"
a := form [2n 3n] [-0.0r -0.0r -0.0r 0.0r 0.0r 0.0r]
b := form [1n 3n] [1r 2r 3r]
value := math.sin (math.sqrt (math.log1p (math.pow (* a b) 1r)))
"#,
    );
    let id = root(&p, CoreOp::MathSin);
    let inputs = super::loaded(
        &p,
        packed(&[2, 3], &[-0.0, -0.0, -0.0, 0.0, 0.0, 0.0]),
        packed(&[1, 3], &[1.0, 2.0, 3.0]),
    );
    let lookup = |symbol| inputs.get(&symbol);
    let plan = Candidate::new(&p, id, lookup).unwrap();
    let proof = plan.validate(&p, id, 1000, 1, 8, lookup).unwrap();
    let Attempt::Done(Ok(V::Dense(result))) = execute::run(&plan, &proof, Span::default()) else {
        panic!("expected one successful packed result");
    };
    assert_eq!(result.shape(), [2, 3]);
    assert_eq!(
        result
            .real_slice()
            .unwrap()
            .iter()
            .map(|n| n.to_bits())
            .collect::<Vec<_>>(),
        [-0.0_f64, -0.0, -0.0, 0.0, 0.0, 0.0].map(f64::to_bits)
    );
}

#[test]
fn earlier_whole_operand_failure_wins_over_the_first_speculative_tile() {
    let source = format!(
        r#"<< "math"
a := form [66n] [{} 1000r]
b := form [66n] [-1r {}]
!^ =>
    ! print "before"
    ! print (+ (math.exp a) (math.ln b))
"#,
        "0r ".repeat(65),
        "1r ".repeat(65)
    );
    let p = program(&source);
    let policy = ResourcePolicy::default();
    let (span, message) = cli(&p, policy, false).unwrap_err();
    assert_eq!(message, "R0001: nonfinite real result");
    assert!(source[span.start..].starts_with("(math.exp a)"));
    let mut a = vec![0.0; 66];
    a[65] = 1000.0;
    let mut b = vec![1.0; 66];
    b[0] = -1.0;
    let origins = super::loaded(&p, packed(&[66], &a), packed(&[66], &b));
    let lookup = |symbol| origins.get(&symbol);
    let id = root(&p, CoreOp::Add);
    let plan = super::super::proof::Candidate::new(&p, id, lookup).unwrap();
    let checked = plan.validate(&p, id, 1000, 1, 8, lookup).unwrap();
    assert!(matches!(
        super::super::execute::run(&plan, &checked, p.node(id).span),
        super::super::Attempt::Replay
    ));
    let mut sink = Vec::new();
    let error = run_measured_prevalidated(
        &p,
        &mut FsInput,
        &mut std::io::empty(),
        &[],
        &mut sink,
        RuntimeOptions::default(),
    )
    .unwrap_err();
    assert_eq!(error.message, message);
    assert_eq!(sink, b"before\n");
    for max_work in 1..380 {
        let limits = ResourcePolicy { max_work, ..policy };
        assert_eq!(
            cli(&p, limits, true),
            cli(&p, limits, false),
            "work {max_work}"
        );
    }
    for max_depth in 1..10 {
        let limits = ResourcePolicy {
            max_depth,
            ..policy
        };
        assert_eq!(
            cli(&p, limits, true),
            cli(&p, limits, false),
            "depth {max_depth}"
        );
    }
}

#[test]
fn rounding_keeps_exact_wide_values_and_a_stricter_exact_bit_limit() {
    let source = r#"<< "math"
compact := form [2n 4n] [-2.5r -3.5r -0.0r -0.1r 2.5r 3.5r 1.1r -9223372036854775808r]
wide := form [3n] [9223372036854775808r 1r -18446744073709551616r]
!^ =>
    ! print (math.round compact, math.floor compact, math.ceil compact, math.trunc compact, math.round wide)
"#;
    let p = program(source);
    let expected = cli(&p, ResourcePolicy::default(), false).unwrap();
    assert!(expected.contains("[-2 -4 0 0 2 4 1 -9223372036854775808]"));
    assert!(expected.contains("[9223372036854775808 1 -18446744073709551616]"));
    assert_eq!(cli(&p, ResourcePolicy::default(), true).unwrap(), expected);
    let limits = ResourcePolicy {
        max_exact_bits: 8,
        ..ResourcePolicy::default()
    };
    assert_eq!(cli(&p, limits, true), cli(&p, limits, false));
    assert!(cli(&p, limits, true).unwrap_err().1.contains("bit limit"));
}

#[test]
fn controlled_transcendental_calls_keep_every_reference_checkpoint() {
    let p = program(
        r#"<< "math"
a := form [4n] [-0.0r 0.5r 1r 2r]
!^ =>
    ! print "before"
    ! print (+ (math.exp a) (math.sqrt a))
"#,
    );
    let run = |optimize, cutoff| {
        let mut output = Vec::new();
        let token = CancellationToken::new();
        let result = during_poll_countdown(cutoff, || {
            run_with_host_cancellation(
                &p,
                &mut FsInput,
                &mut std::io::empty(),
                &[],
                &mut output,
                RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                },
                &token,
            )
        })
        .map(|value| value.status);
        (output, result, token.is_cancelled())
    };
    for cutoff in 0..160 {
        let reference = run(false, cutoff);
        assert_eq!(run(true, cutoff), reference, "cancellation poll {cutoff}");
        if reference.1.is_ok() {
            assert!(reference.0.starts_with(b"before\narray [4] [1 "));
            return;
        }
        assert!(reference.2);
        assert_eq!(
            reference.1.unwrap_err().message,
            "R0001: execution cancelled"
        );
    }
    panic!("no controlled run completed");
}

#[test]
fn partial_real_chain_is_ready_only() {
    use super::super::{execute, proof::Candidate, staged, Attempt};
    let p = program(
        r#"<< "math"
a := form [4n] [-0.0r 1r 3r 10r]
value := math.exp (math.sqrt a)
"#,
    );
    let id = root(&p, CoreOp::MathExp);
    let values = super::loaded(&p, packed(&[4], &[-0.0, 1.0, 3.0, 10.0]), V::Unit);
    let lookup = |symbol| values.get(&symbol);
    assert!(staged::Region::admit(&p, id, 10).is_none());
    let plan = Candidate::new(&p, id, lookup).unwrap();
    let proof = plan.validate(&p, id, 1000, 1, 8, lookup).unwrap();
    let Attempt::Done(Ok(V::Dense(result))) = execute::run(&plan, &proof, Span::default()) else {
        panic!("expected checked ready chain");
    };
    let expected = [-0.0_f64, 1.0, 3.0, 10.0].map(|x| libm::exp(x.sqrt()));
    assert_eq!(result.real_slice().unwrap(), expected);
}
