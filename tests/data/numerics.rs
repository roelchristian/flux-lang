use super::script::Script;
use crate::support::{flux, piped_output};
use std::fs;

const WIDE: &str = "340282366920938463463374607431768211457";
const INLINE_MAX: &str = "170141183460469231731687303715884105727";

fn script(source: &str) -> Script {
    Script::new("flux-draft05", "test.flx", source)
}

fn printing(expressions: &[&str]) -> String {
    let mut source = String::from("<< \"io\"\n<< \"math\"\n!^ =>\n");
    for e in expressions {
        source.push_str(&format!("    ! io.print ({e})\n"));
    }
    source
}

fn strict(f: &Script, expected: &str) {
    let check = f.run(Some("check"));
    assert!(
        check.status.success() && check.stdout.is_empty(),
        "check: {}",
        String::from_utf8_lossy(&check.stderr)
    );
    for mode in [Some("run-hir"), None] {
        let out = f.run(mode);
        assert!(
            out.status.success(),
            "{mode:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{mode:?}");
    }
}

#[test]
fn wide_integers_and_rationals_cross_inline_limits_exactly() {
    let source = printing(&[
        &format!("+ {INLINE_MAX}z 1z"),
        &format!("+ {WIDE}n 1n"),
        &format!("- {WIDE}n {WIDE}n"),
        &format!("/ (* {WIDE}z 2z) (* {WIDE}z 3z)"),
        &format!("/ 1z {WIDE}z"),
        &format!("^= math.div 1z {WIDE}z =>\n        _ : 0q\n    "),
        &format!("+ [1z {WIDE}z] 1z"),
    ]);
    strict(
        &script(&source),
        &format!(
            "170141183460469231731687303715884105728\n340282366920938463463374607431768211458\n0\n2/3\n1/{WIDE}\n1/{WIDE}\n[2 340282366920938463463374607431768211458]\n"
        ),
    );
}

#[test]
fn huge_signed_quotients_floor_and_remainders_follow_the_divisor() {
    let source = printing(&[
        &format!("(// -{WIDE}z 7z,% -{WIDE}z 7z)"),
        &format!("(// {WIDE}z -7z,% {WIDE}z -7z)"),
        &format!("(// -{WIDE}z -7z,% -{WIDE}z -7z)"),
    ]);
    strict(
        &script(&source),
        "(-48611766702991209066196372490252601637, 2)\n(-48611766702991209066196372490252601637, -2)\n(48611766702991209066196372490252601636, -5)\n",
    );
}

#[test]
fn decimal_arithmetic_preserves_scale_but_comparison_ignores_it() {
    let source = printing(&[
        "1.20d",
        "+ 1.20d 2.3d",
        "- 1.20d 1.2d",
        "* 1.20d 2.0d",
        "** 1.20d 2n",
        "** 1.20d 0n",
        "+ 1.20d 3z",
        "-: 0.00d",
        "| -1.20d",
        "/ 1.20d 3.0d",
        "+ 1.20d (/ 1z 3z)",
        "= 1.20d 1.2d",
        "== 1.20d 1.2d",
        ".: 1.20d (=: (\\x -> x) [1.2d 1.20d])",
        "=. [1.20d 1.2d 2.30d]",
    ]);
    strict(
        &script(&source),
        "1.20\n3.50\n0.00\n2.400\n1.4400\n1\n4.20\n0.00\n1.20\n2/5\n23/15\n1b\n1b\n?1 [1.2 1.20]\n[1.20 2.30]\n",
    );
}

#[test]
fn quantize_is_exact_half_even_and_preserves_requested_scale() {
    let source = printing(&[
        "math.quantize 2n 2.345d",
        "math.quantize 2n 2.355d",
        "math.quantize 2n -2.345d",
        "math.quantize 2n -2.355d",
        "math.quantize 2n (/ 1z 3z)",
        "math.quantize 4n (/ 5z 2z)",
        "math.quantize 0n (/ -5z 2z)",
        "math.quantize 0n (/ -7z 2z)",
        ":d (/ 7z 40z)",
        ":d 0.125r",
        ":d 0.1200d",
    ]);
    strict(
        &script(&source),
        "2.34\n2.36\n-2.34\n-2.36\n0.33\n2.5000\n-2\n-4\n0.175\n0.125\n0.1200\n",
    );
}

#[test]
fn binary64_conversions_cover_subnormal_and_ties_to_even() {
    let source = printing(&[
        "= (:q 5e-324r) (/ 1z (** 2z 1074n))",
        "= (:r (/ 1z (** 2z 1074n))) 5e-324r",
        "= (:r (/ 1z (** 2z 1075n))) 0r",
        "= (:r (+ 1q (/ 1z (** 2z 53n)))) 1r",
        "= (:r (+ 1q (/ 3z (** 2z 53n)))) 1.0000000000000004r",
        "= (:r (:q 1.7976931348623157e308r)) 1.7976931348623157e308r",
    ]);
    strict(&script(&source), "1b\n1b\n1b\n1b\n1b\n1b\n");
}

#[test]
fn unchecked_failures_are_diagnostics_but_checked_division_returns_a_result() {
    let source =
        printing(&["^= math.div 2q 0q =>\n        divzero : 7q\n        range : 8q\n    "]);
    strict(&script(&source), "7\n");
    for (expression, expected) in [
        ("/ 1.20d 0.00d", "division by zero"),
        ("- 0n 1n", "natural subtraction underflow"),
        (":d (/ 1z 3z)", "decimal"),
        (":r (** 2z 1024n)", "nonfinite"),
    ] {
        let f = script(&printing(&[expression]));
        assert!(f.run(Some("check")).status.success(), "{expression}");
        let out = f.run(Some("run-hir"));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && out.stdout.is_empty() && stderr.contains(expected),
            "{expression}: {stderr}"
        );
    }
}

#[test]
fn csv_preserves_decimal_scale_and_wide_rational_cells() {
    let source = r#"
<< "csv"
<< "io"
err ::
    | csvfail csverr
    | iofail ioerr
row :: { price:d, amount:z, rate:q }
! =>
    (^ =>
        table:#row := (^= ! csv.read "in.csv" =>
            e : ^: csvfail e
        )
        (^= ! io.print (.price table, .amount table, .rate table) =>
            e : ^: iofail e
        )
        (^= ! csv.write "out.csv" table =>
            e : ^: csvfail e
        )
        ()
    )
"#;
    let f = script(source);
    let csv = format!("price,amount,rate\n123.4500,{WIDE},1/{WIDE}\n-0.50,-{WIDE},2/3\n");
    fs::write(f.path().join("in.csv"), &csv).unwrap();
    let check = f.run(Some("check"));
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    assert!(!f.path().join("out.csv").exists());
    let run = f.run(Some("run-hir"));
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        format!("([123.4500 -0.50], [{WIDE} -{WIDE}], [1/{WIDE} 2/3])\n")
    );
    let rewritten = fs::read_to_string(f.path().join("out.csv")).unwrap();
    assert_eq!(rewritten.replace("\r\n", "\n"), csv);
}

#[test]
fn repl_reports_domains_and_preserves_display_scale() {
    let source = format!("+ {WIDE}z 1z\n+ 1.20d 2.3d\n/ 1.20d 3.0d\n:q\n");
    let out = piped_output(&mut flux(), source.as_bytes());
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "340282366920938463463374607431768211458 : z\n3.50 : d\n2/5 : q\n"
    );
}

#[test]
fn wide_values_keep_collection_order_and_reduction_types() {
    let source = printing(&[
        &format!(".. {WIDE}z (+ {WIDE}z 2z)"),
        &format!("[: {WIDE}n [1z 2z]"),
        &format!(":] {WIDE}n [1z 2z]"),
        &format!(".: {WIDE}n [1z 2z]"),
        "+/ [1.20d 2.3d]",
        "*/ [1.20d 2.0d]",
        &format!("** -1z {WIDE}n"),
    ]);
    strict(
        &script(&source),
        &format!(
            "[{WIDE} 340282366920938463463374607431768211458 340282366920938463463374607431768211459]\n[1 2]\n[]\n?0\n3.50\n2.400\n-1\n"
        ),
    );
}

#[test]
fn numeric_resource_guards_are_not_machine_overflow_or_rounding() {
    let source = printing(&[
        "= (** 2z 1048575n) (* 2z (** 2z 1048574n))",
        "math.quantize 10000n 0q",
        "^= math.div (** 2z 600000n) (/ 1z (** 2z 600000n)) =>\n        divzero : 7q\n        range : 9q\n    ",
    ]);
    strict(
        &script(&source),
        &format!("1b\n0.{}\n9\n", "0".repeat(10_000)),
    );
    for expression in ["** 2z 1048576n", "math.quantize 10001n 0q"] {
        let f = script(&printing(&[expression]));
        assert!(f.run(Some("check")).status.success(), "{expression}");
        let output = f.run(Some("run-hir"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && output.stdout.is_empty() && stderr.contains("resource"),
            "{expression}: {stderr}"
        );
    }
}

#[test]
fn decimal_does_not_hide_approximation_or_inexact_scale_types() {
    for expression in [
        "+ 1.20d 0.5r",
        "math.quantize 2n 1.25r",
        "math.quantize 2z 1.20d",
        "// 1.20d 1z",
    ] {
        let f = script(&printing(&[expression]));
        let result = f.run(Some("check"));
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && stderr.contains("E0200"),
            "{expression}: {stderr}"
        );
    }
}

#[test]
fn wide_values_keep_a_persistent_host_reservation_but_aliases_share() {
    use super::specialised_arrays::{equivalent, equivalent_policies, Outcome};

    // Construct the operands directly to isolate ownership from the
    // separately admitted scratch space of an exponentiation.
    let digits = "0".repeat(5999);
    let a = format!("1{digits}z");
    let b = format!("2{digits}z");
    let source = format!(
        r#"!^ =>
    ! print "entered"
    a := {a}
    b := {b}
    ! print (< a b)
"#
    );
    equivalent_policies(
        &source,
        &[
            (Outcome::Ok("entered\n1b\n"), &[]),
            (
                Outcome::fault(
                    "entered\n",
                    &["R0001", "tracked runtime memory", "test.flx:4:"],
                ),
                &[("FLUX_MAX_MEMORY", "4096")],
            ),
        ],
    );
    equivalent(
        &format!(
            r#"!^ =>
    ! print "entered"
    a := {a}
    aliases := (a, a, a)
    ! print (= (.1 aliases) (.3 aliases))
"#
        ),
        Outcome::Ok("entered\n1b\n"),
        &[("FLUX_MAX_MEMORY", "4096")],
    );
}

#[test]
fn a_checked_division_cannot_recover_host_memory_exhaustion() {
    use super::specialised_arrays::{equivalent_policies, Outcome};

    let source = format!(
        r#"<< "math"
!^ =>
    ! print "entered"
    denominator := 1{}z
    answer := (^= math.div 1q denominator =>
        _ : 0q
    )
    ! print (= 0q answer)
"#,
        "0".repeat(5999)
    );
    equivalent_policies(
        &source,
        &[
            (Outcome::Ok("entered\n0b\n"), &[]),
            (
                Outcome::fault(
                    "entered\n",
                    &["R0001", "tracked runtime memory", "test.flx:5:"],
                ),
                &[("FLUX_MAX_MEMORY", "4096")],
            ),
        ],
    );
}

#[test]
fn weighted_wide_operations_use_the_same_fuel_across_checked_entry_points() {
    use super::specialised_arrays::{equivalent, Outcome};

    let setup = format!(
        "<< \"math\"\nwide_small := {}z\nwide_large := {}z\n",
        "1".repeat(80),
        "1".repeat(8000)
    );
    let make = |expr: &str| {
        format!(
            "{setup}!^ =>\n    ! print \"entered\"\n    result := {expr}\n    ! print \"done\"\n"
        )
    };
    let work = |source: &str| {
        let f = script(source);
        let inspect = |generic| {
            let mut cmd = f.command(Some("phases"));
            crate::support::configure_execution(&mut cmd, generic, &[]);
            let out = cmd.env("FLUX_MACHINA_METRICS", "1").output().unwrap();
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{stderr}");
            assert_eq!(out.stdout, b"entered\ndone\n");
            stderr
                .lines()
                .find_map(|s| s.strip_prefix("work_units\t"))
                .unwrap()
                .parse::<usize>()
                .unwrap()
        };
        let optimized = inspect(false);
        assert_eq!(optimized, inspect(true));
        optimized
    };
    for (small, large) in [
        ("* wide_small wide_small", "* wide_large wide_large"),
        (
            "@@ &* (wide_small, wide_small)",
            "@@ &* (wide_large, wide_large)",
        ),
        (
            "* [wide_small wide_small] [wide_small wide_small]",
            "* [wide_small wide_large] [wide_small wide_large]",
        ),
        (
            "* (form [2n] [wide_small wide_small]) (form [2n] [wide_small wide_small])",
            "* (form [2n] [wide_small wide_large]) (form [2n] [wide_small wide_large])",
        ),
        (
            "math.gcd wide_small wide_small",
            "math.gcd wide_large wide_large",
        ),
        (
            "* (:d wide_small) (:d wide_small)",
            "* (:d wide_large) (:d wide_large)",
        ),
    ] {
        let small = make(small);
        let large = make(large);
        let small_work = work(&small);
        let large_work = work(&large);
        assert!(large_work > small_work + 25, "{small_work} → {large_work}");
        let limit = (small_work + (large_work - small_work) / 2).to_string();
        let policy = [("FLUX_MAX_WORK", limit.as_str())];
        equivalent(&small, Outcome::Ok("entered\ndone\n"), &policy);
        equivalent(
            &large,
            Outcome::Fault {
                stdout: "entered\n",
                diagnostic: &["R0001", "execution limit exhausted", "test.flx:6:"],
            },
            &policy,
        );
    }
    let policy = [("FLUX_MAX_MEMORY", "30000")];
    equivalent(
        &make("* wide_small wide_small"),
        Outcome::Ok("entered\ndone\n"),
        &policy,
    );
    equivalent(
        &make("* wide_large wide_large"),
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["R0001", "tracked runtime memory", "test.flx:6:"],
        },
        &policy,
    );
}

#[test]
fn checked_wide_division_keeps_domain_errors_but_not_host_fuel_recoverable() {
    use super::specialised_arrays::{equivalent, Outcome};

    let make = |divisor: &str| {
        format!(
            r#"<< "math"
huge := {}z
!^ =>
    ! print "entered"
    answer := (^= math.div huge {divisor} =>
        divzero : 7q
        range : 9q
    )
    ! print (= answer 7q)
"#,
            "1".repeat(8000)
        )
    };
    let low_work = [("FLUX_MAX_WORK", "32")];
    equivalent(&make("0z"), Outcome::Ok("entered\n1b\n"), &low_work);
    equivalent(
        &make("3z"),
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["R0001", "execution limit exhausted", "test.flx:5:"],
        },
        &low_work,
    );
    equivalent(
        r#"!^ =>
    ! print "entered"
    ! print (** 2z 9000n)
"#,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["R0001", "exact numeric resource bit limit", "test.flx:3:"],
        },
        &[("FLUX_MAX_EXACT_BITS", "9000"), ("FLUX_MAX_WORK", "70")],
    );
}
