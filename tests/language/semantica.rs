use super::fixture::{assert_canonical_runtime_fault, assert_canonical_runtime_success};
use flux_lang::{
    parser,
    semantic::{self, Mode, Policy},
    FsInput, RuntimeOptions,
};

#[test]
fn numeric_and_key_equality_do_not_erase_decimal_representation() {
    assert_canonical_runtime_success(
        r#"
<< json
keyed := #{2.30d : "hit"}
scaled := * 1.0d 2.30d
unscaled := 2.30d
!^ =>
    ! print (= scaled unscaled, .: scaled keyed, scaled, unscaled)
    ! print (json.encode scaled, json.encode unscaled)
    ! print (,. (+/[2] [|[1.20d -1.200d] [2.00d 0.0000d]]), +/ [0.0d -0.00d])
"#,
        &[],
        "(1b, ?1 hit, 2.300, 2.30)\n(ok 2.300, ok 2.30)\n([0.000 2.0000], 0.00)\n",
    );
}

#[test]
fn exact_reassociation_and_erasure_change_observable_limit_failures() {
    let report =
        |expr| format!("!^ =>\n    ! print \"begin\"\n    ! print {expr}\n    ! print \"end\"\n");
    let left = report("(* (* 8z 8z) 0z)");
    let right = report("(* 8z (* 8z 0z))");
    for source in [&left, &right] {
        assert_canonical_runtime_success(source, &[], "begin\n0\nend\n");
    }
    let limit = &[("FLUX_MAX_EXACT_BITS", "6")];
    assert_canonical_runtime_fault(
        &left,
        limit,
        b"begin\n",
        "exact numeric resource bit limit exceeded",
    );
    assert_canonical_runtime_success(&right, limit, "begin\n0\nend\n");
    // An unchosen branch skips the operation. A strict zero multiply did not.
    assert_canonical_runtime_success(
        &report("(? 0b (* 0z (* 8z 8z)) 7z)"),
        limit,
        "begin\n7\nend\n",
    );
}

#[test]
fn optimization_preserves_effect_prefixes_at_each_logical_work_cutoff() {
    let source = r#"
values := [|[1r 2r 3r] [4r 5r 6r]]
!^ =>
    ! print "begin"
    ! print (,. (+/ (+ values values)))
    ! print "end"
"#;
    let program = parser::parse(source).unwrap();
    let checked = semantic::prepare(&program, Mode::Script, Policy::TypedOnly).unwrap();
    assert!(checked
        .numerical_plan()
        .contains("candidate: packed numerical DAG"));
    let observe = |optimize, max_work| {
        let mut sink = Vec::new();
        let mut options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        options.resources.max_work = max_work;
        let outcome = checked.run_with_host_resource_metrics(
            &mut FsInput,
            &mut std::io::empty(),
            &[],
            &mut sink,
            options,
        );
        let observation = outcome
            .map(|(out, metrics)| (out.status, metrics.work_units))
            .map_err(|error| {
                let detail = error.structured().unwrap();
                (detail.category, detail.message.clone(), detail.primary)
            });
        (sink, observation)
    };
    let mut fused_output = Vec::new();
    let (_, numerical) = checked
        .run_with_host_numerical_metrics(
            &mut FsInput,
            &mut std::io::empty(),
            &[],
            &mut fused_output,
            RuntimeOptions {
                optimize: true,
                ..RuntimeOptions::default()
            },
        )
        .unwrap();
    assert!(numerical.plan_fused > 0, "{numerical:?}");

    let (complete, result) = observe(false, 1_000_000);
    assert_eq!(complete, b"begin\n[12 30]\nend\n");
    assert_eq!(complete, fused_output);
    let (_, charge) = result.unwrap();
    assert!(charge <= 256, "keep this fixture bounded");
    let mut prefixes = std::collections::BTreeSet::new();
    for cutoff in 1..=charge {
        let reference = observe(false, cutoff);
        let optimized = observe(true, cutoff);
        assert_eq!(reference, optimized, "work cutoff {cutoff}");
        prefixes.insert(optimized.0);
    }
    assert!(prefixes.contains(b"begin\n".as_slice()));
    assert!(prefixes.contains(complete.as_slice()));
}

#[test]
fn mixed_decimal_comparison_needs_no_new_stored_coefficient() {
    assert_canonical_runtime_success(
        r#"
!^ =>
    ! print (< 8d 0.0001d, > 8d 0.0001d, = 0d 0.0001d)
    ! print (< -8d -0.0001d, = 0.00d 0.0000d, = 0.1d 0.10d)
"#,
        &[("FLUX_MAX_EXACT_BITS", "6")],
        "(0b, 1b, 0b)\n(1b, 1b, 1b)\n",
    );
}
