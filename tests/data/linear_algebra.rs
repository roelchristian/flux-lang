use crate::support::semantic::{equivalent_canonical as equivalent, Outcome};

#[test]
fn exact_zero_volume_rank_does_not_scan_the_empty_axis() {
    equivalent(
        r#"
<< "lin"
empty:[z] := []
a := form [1000000000n 0n] empty
b := form [0n 1000000000n] empty
!^ =>
    ! print (lin.rank a, lin.rank b)
"#,
        Outcome::Ok("(ok 0, ok 0)\n"),
        &[
            ("FLUX_MAX_ELEMENTS", "1000000000"),
            ("FLUX_MAX_WORK", "100"),
        ],
    );
}

#[test]
fn exact_linear_algebra_checks_both_rhs_forms_and_decimal_domain() {
    equivalent(
        r#"
<< "lin"
a := form [2n 2n] [2.00d 1.0d 1.0d 3.00d]
b := form [2n] [5.00d 5.00d]
rhs := form [2n 2n] [5.00d 0.00d 5.00d 5.00d]
noneq:?array[q] := ?0
noned:?array[d] := ?0
!^ =>
    ! print (lin.trace a, lin.det a, lin.rank a)
    ! print ,. ((^= lin.solve a b =>
        _ : ?! noneq
    ))
    ! print ,. ((^= lin.solve a rhs =>
        _ : ?! noneq
    ))
    ! print ,. ((^= lin.pow a 1n =>
        _ : ?! noned
    ))
"#,
        Outcome::Ok("(ok 5.00, ok 5, ok 2)\n[2 1]\n[2 -1 1 2]\n[2.00 1.0 1.0 3.00]\n"),
        &[],
    );
}

#[test]
fn real_determinant_preserves_updates_from_underflowed_multipliers() {
    // The first two pivot ratios round to zero. The third rounds to the
    // smallest subnormal and also requires a row swap.
    equivalent(
        r#"
<< "lin"
large := :r (** 2z 800n)
small := :r (/ 1z (** 2z 800n))
leading := :r (** 2z 540n)
trailing := :r (/ 3z (** 2z 536n))
a := form [2n 2n] [large large (-: small) small]
b := form [2n 2n] [large large small small]
c := form [2n 2n] [(-: trailing) trailing leading leading]
!^ =>
    ! print (lin.det a, lin.det b, lin.det c)
"#,
        Outcome::Ok("(ok 2, ok 0, ok -96)\n"),
        &[],
    );
}

#[test]
fn solver_domain_failures_are_typed_but_caps_are_fatal() {
    equivalent(
        r#"
<< "lin"
a := form [2n 2n] [1z 2z 1z 2z]
b := form [1n] [1z]
!^ =>
    ! print (lin.inv a, lin.solve a b)
"#,
        Outcome::Ok("(err singular, err badshape)\n"),
        &[],
    );
    equivalent(
        r#"
<< "lin"
a := form [2n 2n] [1152921504606846976z 0z 0z 1152921504606846976z]
!^ =>
    ! print "started"
    ! print lin.det a
"#,
        Outcome::Fault {
            stdout: "started\n",
            diagnostic: &["R0001", "bit limit", "test.flx:6:"],
        },
        &[("FLUX_MAX_EXACT_BITS", "105")],
    );
}

#[test]
fn complex_components_stay_finite_before_the_final_rounding() {
    equivalent(
        r#"
<< "cx"
a := cx.make 1.4e308r 3.5e307r
b := cx.make 1.3r 0.325r
c := cx.make 1e-300r 1e-300r
p := * a b
q := / a a
r := / c c
z := cx.conj (cx.make 1r 0r)
!^ =>
    ! print (> cx.re p 1.7e308r, > cx.im p 9e307r, q, r, cx.im z)
"#,
        Outcome::Ok("(1b, 1b, cx(1, 0), cx(1, 0), -0)\n"),
        &[],
    );
}

#[test]
fn reserved_linear_error_constructor_remains_available_and_distinct() {
    equivalent(
        r#"
<< "lin"
<< "num"

in_linear(err: linerr): b := ?= err =>
    lin.noconverge : 1b
    _ : 0b

in_solver(err: solvererr): b := ?= err =>
    num.noconverge : 1b
    _ : 0b

!^ =>
    ! print (in_linear lin.noconverge, in_linear lin.singular, in_solver num.noconverge)
"#,
        Outcome::Ok("(1b, 0b, 1b)\n"),
        &[],
    );
}

#[test]
fn complex_analysis_preserves_branch_cuts_and_scales_extreme_components() {
    equivalent(
        r#"
<< cx
upper := cx.make -4r 0r
lower := cx.conj upper
huge := cx.make 1.7e308r 1.7e308r
tiny := cx.make 5e-324r 0r
edge := cx.exp (cx.make 710r 0.7853981633974483r)
upper_log := cx.ln upper
lower_log := cx.ln lower
near_unit := cx.ln (cx.make 1r 1e-9r)
under := cx.exp (cx.make -744.95r 0.7853981633974483r)
large_n := ** 2n 1024n
!^ =>
    ! print (cx.sqrt upper, cx.sqrt lower, cx.root 2n lower)
    ! print (cx.im upper_log, cx.im lower_log)
    ! print (> cx.re (cx.sqrt huge) 1e154r, > cx.re (cx.sqrt tiny) 0r, > cx.re (cx.ln huge) 709r)
    ! print (> cx.re edge 1e308r, > cx.im edge 1e308r, > cx.re near_unit 0r)
    ! print (> cx.im (cx.root large_n upper) 0r, < cx.im (cx.root large_n lower) 0r, under)
"#,
        Outcome::Ok(
            "(cx(0, 2), cx(0, -2), cx(0, -2))\n(3.141592653589793, -3.141592653589793)\n(1b, 1b, 1b)\n(1b, 1b, 1b)\n(1b, 1b, cx(0, 0))\n",
        ),
        &[],
    );
}

#[test]
fn complex_natural_powers_lift_and_remain_first_class() {
    equivalent(
        r#"
<< cx
i := cx.make 0r 1r
z := cx.make 1r 1r
zero := cx.make 0r 0r
pow : cx -> n -> cx := &**
square := @ pow z
degrees := [|2n 3n]
very_wide := + (** 2n 256n) 3n
!^ =>
    ! print (@ square 2n, ** zero 0n, ** i very_wide)
    ! print (** [i i] [2n 3n])
    ! print ,. (** i degrees)
    ! print (< (cx.abs (- (cx.root 3n (cx.polar 8r 0r)) (cx.make 2r 0r))) 1e-14r, @ &cx.exp zero)
"#,
        Outcome::Ok(
            "(cx(0, 2), cx(1, 0), cx(0, -1))\n[cx(-1, 0) cx(0, -1)]\n[cx(-1, 0) cx(0, -1)]\n(1b, cx(1, 0))\n",
        ),
        &[],
    );
}

#[test]
fn complex_analysis_failures_and_power_iteration_limits_are_fatal() {
    for (expression, message, env) in [
        (
            "cx.root 0n z",
            "complex root degree must be positive",
            &[][..],
        ),
        (
            "cx.ln (cx.make 0r 0r)",
            "complex logarithm of zero",
            &[][..],
        ),
        (
            "cx.exp (cx.make 1000r 0r)",
            "nonfinite complex result",
            &[][..],
        ),
        (
            "** z 19n",
            "runtime numeric iteration limit exceeded",
            &[("FLUX_MAX_NUMERIC_ITERATIONS", "3")][..],
        ),
    ] {
        equivalent(
            &format!("<< cx\nz := cx.make 1r 1r\n!^ =>\n    ! print \"before\"\n    ! print {expression}\n"),
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["R0001", message],
            },
            env,
        );
    }
}

#[test]
fn diagonalis_shares_logical_coordinates_and_exact_decimal_contracts() {
    equivalent(
        include_str!("../../examples/mathematics/diagonal-geometry.flx"),
        Outcome::Ok("ok (([1.20 6.00], 1b), ([1.20 0 0 6.00], 7.20), ([1 1], 2))\n"),
        &[],
    );
}

#[test]
fn diagonalis_keeps_real_zero_signs_compact_domains_and_wide_fallback() {
    equivalent(
        r#"
<< arr
<< lin

real := arr.diag ([|[-0.0r 1r] [2r 3r]])
natural := [|18446744073709551615n 2n]
signed := [|-9223372036854775808z 2z]
wide := [|1267650600228229401496703205376z -3z]

result := ^ =>
    r := ^? lin.diag real
    n := ^? lin.diag natural
    z := ^? lin.diag signed
    w := ^? lin.diag wide
    (,. r, ,. n, ,. z, ,. w)

!^ =>
    ! print result
"#,
        Outcome::Ok(concat!(
            "ok ([-0 0 0 3], [18446744073709551615 0 0 2], ",
            "[-9223372036854775808 0 0 2], [1267650600228229401496703205376 0 0 -3])\n",
        )),
        &[],
    );
}

#[test]
fn diagonalis_trace_reads_in_order_without_changing_typed_shape_errors() {
    equivalent(
        r#"
<< arr
<< lin

empty: [d] := []
square := form [0n 0n] empty
rect := form [0n 2n] empty
scalar := form [] [1d]
ordered := [|[1e16r 0r 0r] [0r 1r 0r] [0r 0r -1e16r]]

!^ =>
    ! print (lin.trace square, lin.trace rect, lin.diag scalar, lin.diag rect)
    ! print (lin.trace ordered, +/ (arr.diag ordered))
"#,
        Outcome::Ok("(ok 0, err badshape, err badshape, ok array [0] [])\n(ok 0, array [] [0])\n"),
        &[],
    );
    equivalent(
        r#"
<< arr

!^ =>
    ! print "arr"
    ! print (arr.diag [|2z 3z])
"#,
        Outcome::Fault {
            stdout: "arr\n",
            diagnostic: &["arr.diag requires a rank-two array"],
        },
        &[],
    );
}

#[test]
fn diagonalis_packed_constructor_reduces_payload_without_changing_work() {
    use super::script::Script;
    use crate::support::configure_execution;

    let fixture = Script::canonical(
        "flux-diagonalis",
        "test.flx",
        include_str!("../../tests/fixtures/numerical/diagonal-matrix.flx"),
    );
    let profile = |generic| {
        let mut command = fixture.command(Some("profile"));
        configure_execution(&mut command, generic, &[]);
        let process = command.output().expect("run resource profile");
        assert!(process.status.success(), "{process:?}");
        assert_eq!(process.stdout, b"ok ([128 128], 8256)\n");
        let stderr = String::from_utf8(process.stderr).unwrap();
        let metric = |name| {
            stderr
                .lines()
                .filter_map(|line| line.split_once('\t'))
                .find_map(|(key, value)| (name == key).then(|| value.parse::<usize>().unwrap()))
                .unwrap_or_else(|| panic!("missing {name}: {stderr}"))
        };
        (metric("work_units"), metric("tracked_peak_bytes"))
    };
    let packed = profile(false);
    let generic = profile(true);
    assert_eq!(packed.0, generic.0);
    assert!(packed.1 < generic.1, "{packed:?} >= {generic:?}");
}
