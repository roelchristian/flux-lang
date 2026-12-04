use super::script::Script;
use crate::support::semantic::{equivalent, equivalent_policies, Outcome};
use crate::support::semantic::{equivalent_cli, equivalent_policies_cli};

#[test]
fn host_element_policy_can_lower_and_raise_the_collection_ceiling() {
    let source = r#"
!^ =>
    ! print "before"
    m := form [4n 5n] (.. 1z 20z)
    ! print (# m, dim m)
"#;
    equivalent_policies_cli(
        source,
        &[
            (Outcome::Ok("before\n(20, [4 5])\n"), &[]),
            (
                Outcome::fault("before\n", &["R0001", "limit"]),
                &[("FLUX_MAX_ELEMENTS", "19")],
            ),
        ],
    );
    // The same override must permit both the source range and the dense form.
    equivalent_cli(
        r#"!^ =>
    ! print (# (form [100001n] (.. 1z 100001z)))"#,
        Outcome::Ok("100001\n"),
        &[("FLUX_MAX_ELEMENTS", "100001")],
    );
}

#[test]
fn host_rank_policy_applies_to_logical_shapes_including_empty_shapes() {
    let source = r#"
empty:[z] := []
a := form [2n 0n 3n] empty
!^ =>
    ! print (dim a, # a)
"#;
    equivalent_policies_cli(
        source,
        &[
            (Outcome::Ok("([2 0 3], 0)\n"), &[]),
            (
                Outcome::Fault {
                    stdout: "",
                    diagnostic: &["R0001", "rank"],
                },
                &[("FLUX_MAX_RANK", "2")],
            ),
        ],
    );
}

#[test]
fn memory_and_work_limits_fault_before_executing_later_statements() {
    equivalent_cli(
        r#"
!^ =>
    ! print "before"
    n := form [30n 40n] (.. 1z 1200z)
    ! print # n
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "memory"],
        },
        &[("FLUX_MAX_MEMORY", "4096")],
    );
    equivalent_cli(
        r#"
<< "arr"
m := form [8n 8n] (.. 1z 64z)
!^ =>
    ! print "before"
    ! print # (arr.mul m m)
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "limit"],
        },
        &[("FLUX_MAX_WORK", "400")],
    );
}

#[test]
fn tracked_memory_admission_depends_on_physical_layout() {
    let fixture = Script::new(
        "flux-machina-layout-budget",
        "test.flx",
        r#"
!^ =>
    ! print "entered"
    a := form [256n] (.. 4z 259z)
    ! print (# a, ?! (.: [1n] a))
"#,
    );
    fixture.check_hir();
    // The 2 KiB packed buffer plus checked frame/literal payloads fit; 256
    // boxed generic cells do not. Avoid materializing the entire output.
    let policy = [("FLUX_MAX_MEMORY", "4096")];
    for mode in [None, Some("run-hir")] {
        let mut optimized = fixture.command(mode);
        crate::support::configure_execution(&mut optimized, false, &policy);
        let optimized = optimized.output().expect("invoke optimized Flux");
        assert!(
            optimized.status.success() && optimized.stderr.is_empty(),
            "{mode:?}: {}",
            String::from_utf8_lossy(&optimized.stderr)
        );
        assert_eq!(optimized.stdout, b"entered\n(256, 4)\n");

        let mut generic = fixture.command(mode);
        crate::support::configure_execution(&mut generic, true, &policy);
        let generic = generic.output().expect("invoke generic Flux");
        assert!(!generic.status.success(), "{mode:?}");
        assert_eq!(generic.stdout, b"entered\n");
        let error = String::from_utf8_lossy(&generic.stderr);
        assert!(
            error.contains("R0001") && error.contains("memory"),
            "{error}"
        );
    }
}

#[test]
fn exact_arithmetic_does_not_escape_the_host_bit_budget_on_a_packed_path() {
    equivalent_cli(
        r#"
a := form [2n] [9223372036854775807z 1z]
!^ =>
    ! print "before"
    ! print ,. (* a a)
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "bit"],
        },
        &[("FLUX_MAX_EXACT_BITS", "64")],
    );
}

#[test]
fn invalid_host_policy_is_not_silently_ignored() {
    let script = Script::new(
        "flux-machina-invalid",
        "test.flx",
        "!^ =>\n    ! print 7z\n",
    );
    for (name, bad) in [
        ("FLUX_OPTIMIZE", "perhaps"),
        ("FLUX_MAX_ELEMENTS", "0"),
        ("FLUX_MAX_MEMORY", "-1"),
        ("FLUX_MAX_RANK", "17"),
        ("FLUX_MAX_WORK", "184467440737095516160"),
    ] {
        let field = name.trim_start_matches("FLUX_").to_ascii_lowercase();
        for mode in [None, Some("run-hir")] {
            let mut command = script.command(mode);
            crate::support::configure_execution(&mut command, false, &[(name, bad)]);
            let result = command.output().expect("invoke Flux");
            let error = String::from_utf8_lossy(&result.stderr);
            assert!(
                !result.status.success()
                    && result.stdout.is_empty()
                    && (error.contains(name) || error.contains(&field)),
                "{mode:?}: {name}={bad} accepted or not diagnosed: {error}"
            );
        }
    }
}

#[test]
fn added_scan_seed_cannot_cross_the_collection_budget_or_invoke_the_callback() {
    equivalent(
        r#"
<< "arr"
bad(a,b:z):z := // a 0z
m := form [2n 5n] (.. 1z 10z)
!^ =>
    ! print "before"
    ! print ,. (arr.scana 2n &bad 0z m)
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "limit"],
        },
        &[("FLUX_MAX_ELEMENTS", "10")],
    );
}

#[test]
fn host_numerical_budget_remains_fatal_outside_result_recovery() {
    let source = r#"
<< "num"
square(x:r):r := * x x
!^ =>
    ! print "before"
    answer := (^= num.diff &square 2r 0.25r =>
        _ : 0r
    )
    ! print answer
"#;
    equivalent_policies_cli(
        source,
        &[
            (Outcome::Ok("before\n4\n"), &[]),
            (
                Outcome::fault("before\n", &["R0001", "iteration"]),
                &[("FLUX_MAX_NUMERIC_ITERATIONS", "1")],
            ),
        ],
    );
}

#[test]
fn host_depth_limit_is_respected_by_the_generic_and_optimized_walk() {
    let source = r#"
recur(x:n):n := (? =>
    = x 0n : 0n
    _ : + 1n recur (- x 1n)
)
!^ =>
    ! print "before"
    ! print (recur 8n)
"#;
    equivalent_policies_cli(
        source,
        &[
            (Outcome::Ok("before\n8\n"), &[]),
            (
                Outcome::fault("before\n", &["R0001", "limit"]),
                &[("FLUX_MAX_DEPTH", "6")],
            ),
        ],
    );
}

#[test]
fn live_strings_share_a_lease_and_independent_values_do_not() {
    let text = "f".repeat(30_000);
    let script = |second: &str| {
        format!(
            "!^ =>\n    first := \"{text}\"\n    ! print \"first\"\n    second := {second}\n    ! print (+ (# first) (# second))\n"
        )
    };
    let policy = [("FLUX_MAX_MEMORY", "50000")];
    equivalent(&script("first"), Outcome::Ok("first\n60000\n"), &policy);
    equivalent(
        &script(&format!("\"{text}\"")),
        Outcome::Fault {
            stdout: "first\n",
            diagnostic: &["R0001", "tracked runtime memory limit"],
        },
        &policy,
    );
}

#[test]
fn native_sequence_results_are_charged_until_the_last_alias_dies() {
    let aliased = r#"
!^ =>
    ! print "entered"
    xs := .. 1z 2000z
    left := + xs 1z
    right := left
    ! print (# left, # right)
"#;
    let independent = aliased.replace("right := left", "right := - xs 1z");
    // In either evaluator two 2,000-cell backings fit. Three do not.
    let policy = [("FLUX_MAX_MEMORY", "240000")];
    equivalent(aliased, Outcome::Ok("entered\n(2000, 2000)\n"), &policy);
    equivalent(
        &independent,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["R0001", "tracked runtime memory limit"],
        },
        &policy,
    );
}

#[test]
fn indexed_selection_checks_absence_before_reserving_the_success_result() {
    let source = r#"
<< "arr"
!^ =>
    indices := .. 1n 2000n
    ! print arr.select indices [1z]
"#;
    // The indices fit, but there is no room for a second sequence of
    // the same length. An out-of-bounds index returns a typed absence.
    equivalent(
        source,
        Outcome::Ok("?0\n"),
        &[("FLUX_MAX_MEMORY", "130000")],
    );
}

#[test]
fn statistical_sequence_result_keeps_its_existing_capacity_reservation() {
    let source = r#"
<< "stat"
!^ =>
    xs := .. 1z 2000z
    first := stat.cumsum xs
    ! print # first
    second := stat.cumsum xs
    ! print # second
"#;
    equivalent(
        source,
        Outcome::Fault {
            stdout: "2000\n",
            diagnostic: &["R0001", "tracked runtime memory limit"],
        },
        &[("FLUX_MAX_MEMORY", "240000")],
    );
}

#[test]
fn a_projected_bootstrap_sample_keeps_its_share_of_the_output_reservation() {
    let sample = "?! (.: 1n (.1 (?! (res.optional (rng.bootstrap seed 1n 1000n 1n)))))";
    let source = |use_sample: &str| {
        format!(
            r#"
<< "rng"
<< "res"
!^ =>
    seed := ?! (res.optional (rng.seed 7n))
    {use_sample}
    extra := .1 (?! (res.optional (rng.perm seed 1000n)))
    ! print # extra
"#
        )
    };
    let policy = [("FLUX_MAX_MEMORY", "110000")];
    // Both samples fit on their own. Keeping the projected sample retains its
    // inner reservation, even after the outer bootstrap result is dropped.
    equivalent(
        &source(&format!("! print # ({sample})")),
        Outcome::Ok("1000\n1000\n"),
        &policy,
    );
    equivalent(
        &source(&format!("kept := {sample}\n    ! print # kept")),
        Outcome::Fault {
            stdout: "1000\n",
            diagnostic: &["R0001", "tracked runtime memory limit"],
        },
        &policy,
    );
}

#[test]
fn lexical_frame_ceiling_counts_root_and_preserves_effect_prefix() {
    let src = r#"
next(x:z):z := + x 1z
!^ =>
    ! print "entered"
    ! print next 7z
"#;
    equivalent_cli(
        src,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["R0001", "live lexical frame limit"],
        },
        &[("FLUX_MAX_FRAMES", "3")],
    );
    equivalent_cli(
        src,
        Outcome::Ok("entered\n8\n"),
        &[("FLUX_MAX_FRAMES", "4")],
    );
}

#[test]
fn lexical_storage_growth_is_admitted_before_its_own_initializer_effect() {
    let source = r#"!^ =>
    ! print "entered"
    a := 1z
    b := 2z
    c := 3z
    d := 4z
    fifth := ^? (! print "not run")
    ! print (+ a (+ b (+ c d)))
"#;
    // The fifth occupied lexical index exceeds a four-slot backing.
    // With Substantia's narrower value slots, 345 bytes admits the first
    // four values but rejects the fifth slot at the binding span, before its
    // initializer is evaluated. The former 375-byte cap instead admits the
    // fifth slot and fails inside the initializer.
    equivalent_policies(
        source,
        &[
            (Outcome::Ok("entered\nnot run\n10\n"), &[]),
            (
                Outcome::fault(
                    "entered\n",
                    &["R0001", "tracked runtime memory limit", "test.flx:7:5:"],
                ),
                &[("FLUX_MAX_MEMORY", "345")],
            ),
        ],
    );
}
