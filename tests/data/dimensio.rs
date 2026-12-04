//! Batched maths is source composition, not a new rank-map semantics.
use super::{
    script::Script,
    specialised_arrays::{equivalent_canonical as equivalent, Outcome},
};
use crate::support::configure_execution;

const MODULE: &str = include_str!("../../examples/mathematics/batched/batch.flx");
const DEMO: &str = include_str!("../../examples/mathematics/batched/demo.flx");
const EMPTY: &str = include_str!("../../tests/fixtures/numerical/batched-empty.flx");
const FIRST_FAULT: &str = include_str!("../../tests/fixtures/numerical/batched-first-fault.flx");
const DEMO_OUTPUT: &str = concat!(
    "([?1 2 ?1 5], [?1 5/2 ?1 7/2 ?1 9/2], [ok 8 ok 1])\n",
    "ok array [2 2 2] [1/2 0 0 1/4 1 0 0 1]\n",
    "ok array [2 2 1] [4 4 3 5]\n",
    "ok ([2 3 2], [2 2 2], 1b)\n",
);

fn matrix(source: &str, limits: &[(&str, &str)], expected: Outcome<'_>) {
    let source = source.replace(
        "../../../examples/mathematics/batched/batch.flx",
        "./batch.flx",
    );
    let script = Script::canonical("flux-dimensio", "test.flx", &source);
    script.write("batch.flx", MODULE);
    script.check_hir();

    for mode in [None, Some("run-hir")] {
        let run = |generic| {
            let mut cmd = script.command(mode);
            configure_execution(&mut cmd, generic, limits);
            cmd.output().expect("invoke checked batch program")
        };
        let optimized = run(false);
        let reference = run(true);
        assert_eq!(
            (&optimized.status, &optimized.stdout, &optimized.stderr),
            (&reference.status, &reference.stdout, &reference.stderr),
            "{mode:?}, limits={limits:?}"
        );
        let err = String::from_utf8_lossy(&optimized.stderr);
        match expected {
            Outcome::Ok(stdout) => {
                assert!(optimized.status.success() && err.is_empty(), "{err}");
                assert_eq!(optimized.stdout, stdout.as_bytes());
            }
            Outcome::Fault { stdout, diagnostic } => {
                assert!(!optimized.status.success(), "expected fatal diagnostic");
                assert_eq!(optimized.stdout, stdout.as_bytes());
                for fragment in diagnostic {
                    assert!(err.contains(fragment), "missing {fragment:?}: {err}");
                }
            }
        }
    }
}

#[test]
fn ranked_math_retains_nontrailing_axis_selection_and_boxed_result_types() {
    matrix(DEMO, &[], Outcome::Ok(DEMO_OUTPUT));
    equivalent(
        r#"
<< lin
<< stat
empty_z: [z] := []
none := form [0n 2n 2n] empty_z
empty_matrices := form [2n 0n 0n] empty_z
empty_vectors := form [2n 0n] empty_z
bad := #*[2 1 2] [1z 2z 3z 4z]
single := #*[2 2] [2r 0r 0r 3r]
single_det: array[r ^ linerr |] := @:[2] lin.det single
!^ =>
    ! print (dim (@:[2] lin.det none), ,. (@:[2] lin.det empty_matrices))
    ! print (,. (@:[1] stat.mean empty_vectors), ,. (@:[2] lin.det bad))
    ! print (dim single_det, ,. single_det)
"#,
        Outcome::Ok("([0], [ok 1 ok 1])\n([?0 ?0], [err badshape err badshape])\n([], [ok 6])\n"),
        &[],
    );
}

#[test]
fn empty_frames_and_zero_width_cells_retain_distinct_stacked_shapes() {
    matrix(
        EMPTY,
        &[],
        Outcome::Ok(concat!(
            "ok ([0 2 2], [0 2 1], [0 3 2], [0 2 2], [2 2], [2 3 0], [2 0 0], [2 0 3])\n",
            "(err badshape, err badshape, err badshape)\n",
            "ok array [0 2 2] []\n",
        )),
    );
}

#[test]
fn first_typed_failure_stops_before_a_later_fatal_callback() {
    matrix(
        FIRST_FAULT,
        &[],
        Outcome::fault(
            "err singular\nerr badshape\nbefore\n",
            &["test.flx:10:", "R0001:", "division by zero"],
        ),
    );
}

#[test]
fn a_zero_volume_input_cannot_hide_an_oversize_nonempty_frame() {
    matrix(
        r#"
<< "./batch.flx" : batch
empty: [r] := []
squares := form [11n 11n 0n 0n] empty
!^ =>
    ! print "before"
    ! print batch.inv squares
"#,
        &[("FLUX_MAX_ELEMENTS", "100")],
        Outcome::fault("before\n", &["R0001:", "array element", "limit"]),
    );
}
