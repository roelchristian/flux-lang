//! Bootstrap retains one callback sample and the replicate estimates.
use super::specialised_arrays::{equivalent, Outcome};
use flux_lang::{
    parser::parse,
    semantic::{prepare, Mode, Policy},
    EvaluationStats, FsInput, ResourcePolicy, RuntimeOptions,
};

fn constant_source(samples: usize, replicates: usize) -> String {
    format!(
        r#"
<< "infer"
<< "rng"
constant(xs:[r]):r := 2r
xs:[r] := @: (\ x -> 1r) (.. 1n {samples}n)
report := ^ =>
    seed := ^? rng.seed 2026n
    out := ^? infer.bootstrap seed {replicates}n 0.95r &constant xs
    .1 out
!^ =>
    ! print report
"#
    )
}

fn measure(source: &str, optimize: bool, max_memory: usize) -> EvaluationStats {
    let ast = parse(source).unwrap();
    let program = prepare(&ast, Mode::Inspection, Policy::TypedOnly).unwrap();
    let mut output = Vec::new();
    let result = program
        .view_timed_with_host_options(
            &mut FsInput,
            &mut std::io::empty(),
            &[],
            &mut output,
            RuntimeOptions {
                optimize,
                resources: ResourcePolicy {
                    max_memory,
                    ..ResourcePolicy::default()
                },
            },
        )
        .unwrap();
    assert_eq!(output, b"ok (2, 2)\n");
    result.stats
}

#[test]
fn a_thousand_value_bootstrap_fits_one_megabyte_without_pinning_callback_samples() {
    equivalent(
        &constant_source(1000, 100),
        Outcome::Ok("ok (2, 2)\n"),
        &[("FLUX_MAX_MEMORY", "1000000"), ("FLUX_MAX_FRAMES", "16")],
    );
    for optimize in [false, true] {
        let few = measure(&constant_source(1000, 10), optimize, 1_000_000);
        let many = measure(&constant_source(1000, 100), optimize, 1_000_000);
        let shorter = measure(&constant_source(100, 100), optimize, 1_000_000);
        let peak = |stats: &EvaluationStats| stats.tracked_peak_bytes.unwrap();

        // Ten times as many callbacks add only scalar estimates. Retaining
        // the samples or reserving their aggregate volume exceeds this bound.
        assert!(peak(&many) >= peak(&few));
        assert!(peak(&many) - peak(&few) < 16 * 1024, "{few:?} -> {many:?}");
        assert!(many.work_used > few.work_used);
        assert_eq!(many.frames, few.frames);
        assert!(many.frames <= 4, "{many:?}");

        // A larger live sample still costs memory; the fix must not stop
        // accounting for the samples while removing the aggregate charge.
        assert!(peak(&many) > peak(&shorter) + 900 * 8);
        assert!(
            peak(&many) - peak(&shorter) < 900 * 160,
            "{shorter:?} -> {many:?}"
        );
    }
}

#[test]
fn bootstrap_mean_and_rng_continuation_are_reproducible_under_a_tight_cap() {
    let source = r#"
<< "infer"
<< "rng"
mean(xs:[r]):r := / (+/ xs) (:r (# xs))
!^ =>
    ! print (^ =>
        seed := ^? rng.seed 12n
        out := ^? infer.bootstrap seed 3n 0.5r &mean [1r 2r 3r 4r]
        next := ^? rng.perm (.2 out) 7n
        (.1 out, .1 next)
    )
"#;
    // The stream samples are [4,4,3,2], [3,1,2,4], [3,1,1,1]. Their
    // means are 3.25, 2.5, 1.5; the 25th/75th percentiles are 2/2.875.
    for cap in ["8192", "1000000"] {
        equivalent(
            source,
            Outcome::Ok("ok ((2, 2.875), [4 7 6 2 3 5 1])\n"),
            &[("FLUX_MAX_MEMORY", cap)],
        );
    }
}

#[test]
fn a_single_live_bootstrap_sample_must_fit_and_memory_failure_stays_fatal() {
    // Use a literal so constructing the input itself needs only one backing.
    // It fits 70 KiB; an additional thousand-cell callback sample does not.
    let input = "1r ".repeat(1000);
    let source = format!(
        r#"
<< "infer"
<< "rng"
<< "res"
constant(xs:[r]):r := 2r
xs:[r] := [{input}]
!^ =>
    seed := ?! (res.optional (rng.seed 2026n))
    ! print "entered"
    answer := ^= infer.bootstrap seed 1n 0.95r &constant xs =>
        _ : ((0r,0r),seed)
    ! print (.1 answer)
"#
    );
    equivalent(
        &source,
        Outcome::Ok("entered\n(2, 2)\n"),
        &[("FLUX_MAX_MEMORY", "1000000")],
    );
    equivalent(
        &source,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["R0001", "tracked runtime memory limit", "infer.bootstrap"],
        },
        &[("FLUX_MAX_MEMORY", "70000")],
    );
}

#[test]
fn a_failing_bootstrap_callback_is_not_converted_into_statistical_recovery() {
    equivalent(
        r#"
<< "infer"
<< "rng"
<< "res"
bad(xs:[r]):r := / 1r 0r
!^ =>
    seed := ?! (res.optional (rng.seed 12n))
    ! print "entered"
    answer := ^= infer.bootstrap seed 100n 0.95r &bad [1r 2r] =>
        _ : ((0r,0r),seed)
    ! print (.1 answer)
"#,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["R0001", "division by zero"],
        },
        &[("FLUX_MAX_MEMORY", "8192"), ("FLUX_MAX_FRAMES", "16")],
    );
}
