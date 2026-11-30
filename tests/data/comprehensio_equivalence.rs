//! Guard observable staging before considering comprehension fusion.
use super::specialised_arrays::{equivalent_canonical, Outcome};

#[test]
fn eager_stages_match_combinators_in_generic_and_optimized_execution() {
    equivalent_canonical(
        r#"
xs := [-5z 2z 4z 12z]
squared => * . .
positive => > . 0z
large => > . 10z
direct := [squared ; xs, positive ; large]
staged := ?: &large (@: &squared (?: &positive xs))
!^ =>
    ! print (direct, staged, +/ direct, +/ staged)
"#,
        Outcome::Ok("([16 144], [16 144], 160, 160)\n"),
        &[],
    );
}

#[test]
fn eager_preselection_finishes_before_projection() {
    equivalent_canonical(
        r#"
project(x:n):z := // 1z 0z
select(x:n):b := > (?! (.: x [1z])) 0z
!^ =>
    ! print "entered"
    ! print [project ; [1n 2n], select]
"#,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["cannot unwrap ?0"],
        },
        &[],
    );
}

#[test]
fn resource_denial_and_source_span_are_identical() {
    equivalent_canonical(
        r#"
!^ =>
    ! print "entered"
    ! print +/ [* . . ; .. 1z 20z]
"#,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["prototype range collection limit exceeded", "test.flx:4:"],
        },
        &[("FLUX_MAX_ELEMENTS", "10")],
    );
}

#[test]
fn eager_projection_finishes_before_postselection() {
    equivalent_canonical(
        r#"
absent : ?z := ?0
project(x:z):z := ? (== x 1z) x (?! absent)
select(x:z):b := > (// 1z (- x x)) 0z
!^ =>
    ! print "entered"
    ! print [project ; [1z 2z] ; select]
"#,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["cannot unwrap ?0", "test.flx:3:"],
        },
        &[],
    );
}

#[test]
fn resource_frontiers_keep_the_same_checked_error() {
    use flux_lang::{run_source_with_options, ResourcePolicy, RuntimeOptions};

    let source = r#"
xs := .. 1z 12z
summary := +/ [* . . ; xs, > . 2z ; < . 30z]
!^ =>
    ! print summary
"#;
    let compare = |resources| {
        let optimized = run_source_with_options(
            source,
            RuntimeOptions {
                resources,
                optimize: true,
            },
        )
        .map(|output| output.stdout);
        let baseline = run_source_with_options(
            source,
            RuntimeOptions {
                resources,
                optimize: false,
            },
        )
        .map(|output| output.stdout);
        assert_eq!(optimized, baseline, "{resources:?}");
        baseline
    };
    assert_eq!(compare(ResourcePolicy::default()).unwrap(), "50\n");
    assert!(compare(ResourcePolicy {
        max_work: 1,
        ..ResourcePolicy::default()
    })
    .is_err());
    assert!(compare(ResourcePolicy {
        max_memory: 1,
        ..ResourcePolicy::default()
    })
    .is_err());
    for max_work in 2..=256 {
        let _ = compare(ResourcePolicy {
            max_work,
            ..ResourcePolicy::default()
        });
    }
    for max_memory in (16..=8192).step_by(32) {
        let _ = compare(ResourcePolicy {
            max_memory,
            ..ResourcePolicy::default()
        });
    }
}

#[test]
fn source_failure_precedes_a_computed_projection_capture() {
    equivalent_canonical(
        r#"
absent : ?[z] := ?0
bad_source(dummy: ()): [z] := ?! absent
!^ =>
    ! print [(@= // 1z 0z) ; bad_source ()]
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["cannot unwrap ?0", "test.flx:3:"],
        },
        &[],
    );
}

#[test]
fn projection_capture_is_constructed_even_for_an_empty_source() {
    equivalent_canonical(
        r#"
empty : [z] := []
!^ =>
    ! print [(@= // 1z 0z) ; empty]
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["division by zero", "test.flx:4:"],
        },
        &[],
    );
}
