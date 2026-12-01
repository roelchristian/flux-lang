//! Number-theory collection results obey the active host ceiling before
//! reserving their output, including when nested inside mapped collections.
use super::specialised_arrays::{equivalent, Outcome};

#[test]
fn scalar_referenced_and_mapped_number_theory_results_obey_the_host_ceiling() {
    for (operation, input, diagnostic) in [
        (
            "factor",
            "64n",
            "prime factor list exceeds the collection limit",
        ),
        (
            "divisors",
            "12n",
            "divisor list exceeds the collection limit",
        ),
    ] {
        for expression in [
            format!("math.{operation} {input}"),
            format!("@ &math.{operation} {input}"),
            format!("@: &math.{operation} [{input}]"),
            format!("@: &math.{operation} (form [1n] [{input}])"),
        ] {
            let source = format!(
                "<< \"math\"\n!^ =>\n    ! print \"before\"\n    ! print ({expression})\n    ! print \"after\"\n"
            );
            // Each input and outer mapped collection fits in two cells. The
            // six-element native result must fail at its own admission point.
            equivalent(
                &source,
                Outcome::Fault {
                    stdout: "before\n",
                    diagnostic: &["R0001", diagnostic],
                },
                &[("FLUX_MAX_ELEMENTS", "2")],
            );
        }
    }
}

#[test]
fn exact_collection_boundary_preserves_factor_multiplicity_and_divisor_order() {
    equivalent(
        r#"
<< "math"
!^ =>
    ! print (math.factor 360n)
    ! print (math.divisors 12n)
    ! print (@ &math.factor 64n)
    ! print (@ &math.divisors 12n)
    ! print (@: &math.factor [64n 360n])
    ! print (@: &math.divisors [12n 18n])
    factors := @: &math.factor (form [2n] [64n 360n])
    divisors := @: &math.divisors (form [2n] [12n 18n])
    ! print (dim factors, ,. factors)
    ! print (dim divisors, ,. divisors)
"#,
        Outcome::Ok(concat!(
            "[2 2 2 3 3 5]\n[1 2 3 4 6 12]\n",
            "[2 2 2 2 2 2]\n[1 2 3 4 6 12]\n",
            "[[2 2 2 2 2 2] [2 2 2 3 3 5]]\n",
            "[[1 2 3 4 6 12] [1 2 3 6 9 18]]\n",
            "([2], [[2 2 2 2 2 2] [2 2 2 3 3 5]])\n",
            "([2], [[1 2 3 4 6 12] [1 2 3 6 9 18]])\n",
        )),
        &[("FLUX_MAX_ELEMENTS", "6")],
    );
}

#[test]
fn empty_and_singleton_number_theory_results_fit_the_smallest_host_ceiling() {
    equivalent(
        r#"
<< "math"
!^ =>
    ! print (math.factor 1n)
    ! print (math.divisors 1n)
    ! print (math.factor 97n)
    ! print (@: &math.factor [1n])
    ! print (@: &math.factor [97n])
    ! print (@: &math.divisors (form [1n] [1n]))
"#,
        Outcome::Ok("[]\n[1]\n[97]\n[[]]\n[[97]]\narray [1] [[1]]\n"),
        &[("FLUX_MAX_ELEMENTS", "1")],
    );
    for operation in ["factor", "divisors"] {
        let source = format!(
            "<< \"math\"\n!^ =>\n    ! print \"before\"\n    ! print (math.{operation} 0n)\n"
        );
        equivalent(
            &source,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &[
                    "R0001",
                    "zero has no finite prime factorization or divisor list",
                ],
            },
            &[("FLUX_MAX_ELEMENTS", "1")],
        );
    }
}

#[test]
fn host_collection_failures_cannot_be_recovered_as_typed_result_errors() {
    for (operation, input, diagnostic) in [
        (
            "factor",
            "64n",
            "prime factor list exceeds the collection limit",
        ),
        (
            "divisors",
            "12n",
            "divisor list exceeds the collection limit",
        ),
    ] {
        let source = format!(
            r#"
<< "math"
checked(x:n):[n]^s := ^1 (math.{operation} x)
!^ =>
    ! print "before"
    answer := (^= checked {input} =>
        _ : []
    )
    ! print answer
    ! print "after"
"#
        );
        equivalent(
            &source,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["R0001", diagnostic],
            },
            &[("FLUX_MAX_ELEMENTS", "2")],
        );
    }
}

#[test]
fn raising_the_host_ceiling_keeps_the_native_fixed_collection_bound() {
    for (expression, diagnostic) in [
        (
            "math.factor (** 2n 100001n)",
            "prime factor list exceeds the collection limit",
        ),
        (
            "math.divisors (** 2n 100000n)",
            "divisor list exceeds the collection limit",
        ),
    ] {
        let source =
            format!("<< \"math\"\n!^ =>\n    ! print \"before\"\n    ! print ({expression})\n");
        equivalent(
            &source,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["R0001", diagnostic],
            },
            &[("FLUX_MAX_ELEMENTS", "100001")],
        );
    }
}

#[test]
fn compressed_prime_powers_admit_every_output_cell_before_materialization() {
    for operation in ["factor", "divisors"] {
        for expression in [
            format!("math.{operation} big"),
            format!("@ &math.{operation} big"),
            format!("@: &math.{operation} [big]"),
            format!("@: &math.{operation} (form [1n] [big])"),
        ] {
            let source = format!(
                "<< \"math\"\n!^ =>\n    big := ** 2n 1000n\n    ! print \"before\"\n    ! print # ({expression})\n    ! print \"after\"\n"
            );
            // Removing all powers of two is cheap; the compressed exponent
            // must not hide the thousand-cell native output from host fuel.
            equivalent(
                &source,
                Outcome::Fault {
                    stdout: "before\n",
                    diagnostic: &["R0001", "execution limit exhausted", &expression],
                },
                &[("FLUX_MAX_WORK", "256")],
            );
        }
    }
}

#[test]
fn successive_factor_outputs_share_the_host_work_allowance() {
    let source = r#"
<< "math"
!^ =>
    big := ** 2n 1000n
    ! print # (math.factor big)
    ! print # (math.factor big)
"#;
    equivalent(
        source,
        Outcome::Ok("1000\n1000\n"),
        &[("FLUX_MAX_WORK", "3000")],
    );
    equivalent(
        source,
        Outcome::Fault {
            stdout: "1000\n",
            diagnostic: &["R0001", "execution limit exhausted", "math.factor big"],
        },
        &[("FLUX_MAX_WORK", "1500")],
    );
}

#[test]
fn output_work_exhaustion_cannot_be_recovered_as_a_typed_result_error() {
    for operation in ["factor", "divisors"] {
        let source = format!(
            r#"
<< "math"
checked(x:n):[n]^s := ^1 (math.{operation} x)
!^ =>
    big := ** 2n 1000n
    ! print "before"
    answer := (^= checked big =>
        _ : []
    )
    ! print answer
    ! print "after"
"#
        );
        equivalent(
            &source,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["R0001", "execution limit exhausted"],
            },
            &[("FLUX_MAX_WORK", "256")],
        );
    }
}
