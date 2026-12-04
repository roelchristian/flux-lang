use super::script::Script;
use crate::support::configure_execution;

const REPEATED: &str = include_str!("../../tests/fixtures/numerical/retained-lu.flx");

fn check_cli(source: &str, check: impl Fn(&str)) {
    let script = Script::canonical("flux-factorisatio", "test.flx", source);
    script.check_hir();
    for (mode, vm) in [(Some("run-hir"), false), (None, false), (None, true)] {
        for generic in [false, true] {
            let mut command = script.command(mode);
            configure_execution(&mut command, generic, &[]);
            command.env("FLUX_REGISTRUM", if vm { "1" } else { "0" });
            let result = command.output().unwrap();
            assert!(
                result.status.success() && result.stderr.is_empty(),
                "{mode:?} vm={vm} generic={generic}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            check(&String::from_utf8(result.stdout).unwrap());
        }
    }
}

fn near(line: &str, expected: &[f64]) {
    let text = line.strip_prefix('[').unwrap().strip_suffix(']').unwrap();
    let cells = text
        .split_whitespace()
        .map(|n| n.parse::<f64>().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(cells.len(), expected.len());
    for (&got, &want) in cells.iter().zip(expected) {
        assert!(
            got.is_finite() && (got - want).abs() < 9e-13,
            "{got} != {want}"
        );
    }
}

#[test]
fn one_factor_serves_repeated_vector_matrix_and_strided_right_hand_sides() {
    check_cli(REPEATED, |output| {
        let lines = output.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 11, "{output}");
        near(lines[0], &[1.0, 2.0, 3.0]);
        near(lines[1], &[1.0, -1.0, 2.0, 4.0, 3.0, 2.0]);
        assert_eq!(lines[2], "([3 2], 1b)");
        near(lines[3], &[2.0, 3.0]);
        near(lines[4], &[2.0, 1.0, 3.0, 4.0]);
        assert_eq!(lines[5], "([2 2], 1b)");
        near(lines[6], &[1.0, 2.0]);
        near(lines[7], &[1.0, -2.0, 2.0, 3.0]);
        assert_eq!(&lines[8..], &["[2 2]", "err badshape", "1b"]);
    });
}

#[test]
fn factory_errors_and_solve_errors_stay_typed_and_empty_rank_is_preserved() {
    check_cli(
        r#"
<< lin
empty:[r] := []
square := form [0n 0n] empty
thin := form [3n 0n] empty
short := form [1n 2n] [1r 2r]
singular := form [2n 2n] [1r 2r 2r 4r]
badpositive := form [2n 2n] [2r 0r 0r -1r]
missing:?(array[r] -> array[r]^linerr) := ?0
luf := ^= lin.lu_solver square =>
    _ : ?! missing
qrf := ^= lin.qr_solver 1e-12r thin =>
    _ : ?! missing
cf := ^= lin.cholesky_solver square =>
    _ : ?! missing
!^ =>
    ! print lin.lu_solver short
    ! print lin.lu_solver singular
    ! print lin.qr_solver 1e-12r short
    ! print lin.qr_solver 0r short
    ! print lin.qr_solver 1e-12r singular
    ! print lin.cholesky_solver badpositive
    ! print (@ luf (form [0n] empty))
    ! print (@ qrf (form [3n 2n] [1r 2r 3r 4r 5r 6r]))
    ! print (@ cf (form [0n 2n] empty))
"#,
        |output| {
            assert_eq!(
                output,
                concat!(
                    "err badshape\nerr singular\nerr badshape\nerr badtol\n",
                    "err rankdef\nerr nonposdef\n",
                    "ok array [0] []\nok array [0 2] []\nok array [0 2] []\n",
                ),
            );
        },
    );
}

#[test]
fn solver_parameters_are_checked_real_values_not_decomposition_records() {
    for (declarations, expect) in [
        ("a := form [1n 1n] [2z]\nanswer := lin.lu_solver a", "array[r]"),
        (
            "pretend := .{p := [1n], l := form [1n 1n] [1r], u := form [1n 1n] [1r]}\nanswer := @ pretend (form [1n] [1r])",
            "cannot unify",
        ),
    ] {
        let source = format!("<< lin\n{declarations}\n!^ =>\n    ! print answer\n");
        let script = Script::canonical("flux-factorisatio-type", "test.flx", &source);
        let output = script.run(Some("check"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{source}: {stderr}");
        assert!(stderr.contains(expect), "{source}: {stderr}");
    }
}

#[test]
fn factor_leases_do_not_replace_per_rhs_fatal_work_admission() {
    let source = r#"
<< lin
a := form [2n 2n] [2r 1r 1r 3r]
missing:?(array[r] -> array[r]^linerr) := ?0
f := ^= lin.lu_solver a =>
    _ : ?! missing
b := form [2n] [3r 4r]
!^ =>
    ! print "before"
    ! print (@ f b)
    ! print (@ f b)
    ! print "after"
"#;
    let second = source
        .lines()
        .enumerate()
        .filter_map(|(i, row)| row.contains("! print (@ f b)").then_some(i + 1))
        .last()
        .unwrap();
    let span = format!("test.flx:{second}:");
    let script = Script::canonical("flux-factorisatio-work", "test.flx", source);
    script.check_hir();
    for vm in ["0", "1"] {
        for generic in [false, true] {
            // Use an authored boundary sweep, not a hard-coded old work
            // threshold. A fatal failure at the second call must not
            // invalidate the first completed output or print a linerr.
            let mut found = false;
            for work in (40..=160).step_by(8) {
                let budget = work.to_string();
                let mut command = script.command(None);
                configure_execution(&mut command, generic, &[("FLUX_MAX_WORK", &budget)]);
                command.env("FLUX_REGISTRUM", vm);
                let result = command.output().unwrap();
                let error = String::from_utf8_lossy(&result.stderr);
                if error.contains("prototype execution limit exhausted")
                    && error.contains(&span)
                    && result.stdout == b"before\nok array [2] [1 1]\n"
                {
                    assert!(!result.status.success());
                    found = true;
                    break;
                }
            }
            assert!(
                found,
                "no per-RHS fatal cutoff for vm={vm}, generic={generic}"
            );
        }
    }
}
