//! Relational work must cover repeated variable-width keys, including paths
//! that use checked column projections or abandon a speculative column plan.
use flux_lang::{
    parser::parse,
    semantic::{prepare, Mode, Policy, Prepared},
    EvaluationStats, FsInput, ResourcePolicy, RuntimeOptions,
};

fn attempt(
    program: &Prepared<'_>,
    optimize: bool,
    resources: ResourcePolicy,
) -> Result<(String, EvaluationStats), (usize, String)> {
    program
        .view_timed_with_host_options(
            &mut FsInput,
            &mut std::io::empty(),
            &[],
            &mut Vec::new(),
            RuntimeOptions {
                optimize,
                resources,
            },
        )
        .map(|out| (out.value, out.stats))
        .map_err(|err| (err.start, err.message))
}

fn repeated(cells: &[&str], repetitions: usize) -> String {
    cells
        .iter()
        .cycle()
        .take(cells.len() * repetitions)
        .copied()
        .collect::<Vec<_>>()
        .join(" ")
}

fn width_is_metered(short: &str, wide: &str, expected: &str, minimum_extra: usize) {
    let short_ast = parse(short).unwrap();
    let wide_ast = parse(wide).unwrap();
    let short = prepare(&short_ast, Mode::Inspection, Policy::TypedOnly).unwrap();
    let wide = prepare(&wide_ast, Mode::Inspection, Policy::TypedOnly).unwrap();
    let defaults = ResourcePolicy::default();
    let (_, short_stats) = attempt(&short, false, defaults).unwrap();
    let (_, wide_stats) = attempt(&wide, false, defaults).unwrap();
    assert!(
        wide_stats.work_used > short_stats.work_used + minimum_extra,
        "short: {short_stats:?}, wide: {wide_stats:?}"
    );
    let limited = ResourcePolicy {
        max_work: short_stats.work_used + minimum_extra / 2,
        ..defaults
    };
    for optimize in [false, true] {
        for (program, work) in [
            (&short, short_stats.work_used),
            (&wide, wide_stats.work_used),
        ] {
            let (value, stats) = attempt(program, optimize, defaults).unwrap();
            assert_eq!(value, expected);
            assert_eq!(stats.work_used, work, "optimize={optimize}");
        }
        assert_eq!(attempt(&short, optimize, limited).unwrap().0, expected);
        let error = attempt(&wide, optimize, limited).unwrap_err();
        assert!(error.1.contains("execution limit exhausted"), "{error:?}");
    }
    assert_eq!(
        attempt(&wide, false, limited).unwrap_err(),
        attempt(&wide, true, limited).unwrap_err()
    );
}

#[test]
fn duplicate_heavy_grouping_charges_every_long_key_probe() {
    // Only two keys are retained. Work nevertheless grows with all 128 hash
    // traversals, rather than the number of distinct buckets or live bytes.
    let cells = repeated(&["x", "y"], 64);
    let source = |width| {
        let prefix = "a".repeat(width);
        format!(
            "<< \"df\"\nx := \"{prefix}a\"\ny := \"{prefix}b\"\n\
             t := #: .{{key := [{cells}]}}\n! =>\n    (.value (df.countby &.key t))\n"
        )
    };
    width_is_metered(&source(1), &source(8192), "[64 64]", 8192);
}

#[test]
fn repeated_long_window_partition_keys_spend_work_before_hash_probes() {
    let cells = repeated(&["x"], 64);
    let source = |width| {
        let key = "p".repeat(width);
        format!(
            "<< \"df\"\nx := \"{key}\"\nt := #: .{{part := [{cells}]}}\n\
             order(row) := 0z\n! =>\n    (# (df.rownum &.part &order t))\n"
        )
    };
    width_is_metered(&source(1), &source(8192), "64", 4096);
}

#[test]
fn nested_scaled_decimal_grouping_charges_every_canonicalization() {
    let cells = repeated(&["x"], 128);
    let source = |scale| {
        let fractional = "0".repeat(scale);
        format!(
            "x := (?1 0.{fractional}d, ())\nt := #: .{{key := [{cells}]}}\n\
             ! =>\n    (# (=: &.key t))\n"
        )
    };
    // All values have the same tiny canonical zero key. Work still covers
    // each conversion of the nested decimal's full original written scale.
    width_is_metered(&source(1), &source(8192), "1", 4096);
}

#[test]
fn nested_scaled_decimal_partition_keys_pay_before_normalizing() {
    let cells = repeated(&["x"], 64);
    let source = |scale| {
        let fractional = "0".repeat(scale);
        format!(
            "<< \"df\"\nx := .{{amount := ?1 0.{fractional}d, unit := ()}}\n\
             t := #: .{{part := [{cells}]}}\norder(row) := 0z\n\
             ! =>\n    (# (df.rownum &.part &order t))\n"
        )
    };
    width_is_metered(&source(1), &source(8192), "64", 2048);
}

#[test]
fn optional_text_window_order_charges_width_and_preserves_ties_and_absence() {
    let cells = repeated(&["?1 x", "?0", "?1 y", "?1 x"], 8);
    let source = |width| {
        let prefix = "a".repeat(width);
        format!(
            "<< \"df\"\nx := \"{prefix}a\"\ny := \"{prefix}b\"\n\
             t := #: .{{key := [{cells}]}}\ngroup(row) := ()\n\
             ! =>\n    (df.rank &group &.key t)\n"
        )
    };
    let expected = format!("[{}]", repeated(&["9", "1", "25", "9"], 8));
    width_is_metered(&source(1), &source(8192), &expected, 8192);
}

#[test]
fn wide_exact_window_order_is_metered_through_nested_optional_keys() {
    let cells = repeated(&["?1 (?1 x)", "?1 ?0", "?0", "?1 (?1 y)"], 8);
    let source = |digits| {
        let number = "9".repeat(digits);
        format!(
            "<< \"df\"\nx := {number}z\ny := -: x\nt := #: .{{key := [{cells}]}}\n\
             group(row) := ()\n! =>\n    (df.rank &group &.key t)\n"
        )
    };
    let expected = format!("[{}]", repeated(&["25", "9", "1", "17"], 8));
    width_is_metered(&source(1), &source(4096), &expected, 1024);
}

#[test]
fn singleton_scaled_decimal_order_pays_for_normalization() {
    let source = |scale| {
        let fractional = "0".repeat(scale);
        format!(
            "<< \"df\"\nx := 0.{fractional}d\nt := #: .{{key := [x]}}\n\
             group(row) := ()\n! =>\n    (df.rank &group &.key t)\n"
        )
    };
    // Both keys normalize to zero. Its written scale must still be admitted,
    // even when there are no sort comparisons to perform.
    width_is_metered(&source(1), &source(8192), "[1]", 128);
}

#[test]
fn wide_order_normalization_keeps_strict_callback_failure_first() {
    let fractional = "0".repeat(8192);
    let source = format!(
        "<< \"df\"\nx := 0.{fractional}d\n\
         t := #: .{{key := [x x], id := [1z 0z]}}\n\
         group(row) := ()\nvalue(row) := // 1z (.id row)\n\
         ! =>\n    (df.cumsum &group &.key &value t)\n"
    );
    let ast = parse(&source).unwrap();
    let program = prepare(&ast, Mode::Inspection, Policy::TypedOnly).unwrap();
    let resources = ResourcePolicy {
        max_work: 128,
        ..ResourcePolicy::default()
    };
    // The eventual width allowance exceeds this budget. Every strict row
    // callback still runs before sort admission and pure key normalization.
    let generic = attempt(&program, false, resources).unwrap_err();
    assert!(generic.1.contains("division by zero"), "{generic:?}");
    assert_eq!(generic.0, source.find("// 1z").unwrap());
    assert_eq!(attempt(&program, true, resources).unwrap_err(), generic);
}

#[test]
fn projection_grouping_keeps_work_cutoffs_when_memory_rejects_a_plan() {
    let cells = repeated(&["x", "y", "x", "z"], 16);
    let text = "k".repeat(1024);
    let source = format!(
        "<< \"df\"\nx := \"{text}a\"\ny := \"{text}b\"\nz := \"{text}c\"\n\
         t := #: .{{key := [{cells}]}}\n! =>\n    (# (=: &.key t))\n"
    );
    let ast = parse(&source).unwrap();
    let program = prepare(&ast, Mode::Inspection, Policy::TypedOnly).unwrap();
    let defaults = ResourcePolicy::default();
    let (value, stats) = attempt(&program, false, defaults).unwrap();
    assert_eq!(value, "3");
    let optimized = attempt(&program, true, defaults).unwrap();
    assert_eq!(optimized.0, value);
    assert_eq!(optimized.1.work_used, stats.work_used);

    // Exercise both admission boundaries together: a declined column plan
    // must leave enough work for the same ordinary execution and diagnostic.
    // Physical column layouts may have different memory admission outcomes;
    // compare work exhaustion whenever the ordinary run can reach it.
    let peak = stats.tracked_peak_bytes.unwrap();
    let mut work_faults = 0;
    let mut memory_faults = 0;
    for max_memory in [peak / 2, peak * 3 / 4, peak, peak * 2] {
        for max_work in [stats.work_used / 2, stats.work_used - 1, stats.work_used] {
            let resources = ResourcePolicy {
                max_memory,
                max_work,
                ..defaults
            };
            let generic = attempt(&program, false, resources).map(|out| out.0);
            let optimized = attempt(&program, true, resources).map(|out| out.0);
            match &generic {
                Err((_, message)) if message.contains("execution limit exhausted") => {
                    work_faults += 1;
                    assert_eq!(optimized, generic, "{resources:?}");
                }
                Err((_, message)) if message.contains("memory") => {
                    memory_faults += 1;
                    if let Err((_, message)) = optimized {
                        // A tighter column layout may admit this physical cap
                        // and subsequently reach the logical work ceiling.
                        assert!(
                            message.contains("memory")
                                || message.contains("execution limit exhausted"),
                            "{resources:?}: {message}"
                        );
                    }
                }
                Ok(value) => {
                    assert_eq!(optimized, Ok(value.clone()), "{resources:?}");
                }
                other => panic!("unexpected outcome for {resources:?}: {other:?}"),
            }
        }
    }
    assert!(work_faults > 0 && memory_faults > 0);
}
