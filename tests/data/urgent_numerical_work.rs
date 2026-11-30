//! Native arithmetic must spend the host's allowance across calls as well as
//! respecting each operation's own bound.
use super::specialised_arrays::{equivalent, Outcome};

#[test]
fn polynomial_convolution_spends_work_on_coefficient_pairs() {
    for count in [64, 1000] {
        let source = format!(
            "<< \"poly\"\n!^ =>\n    cs := .. 1z {count}z\n    ! print \"before\"\n    ! print # (poly.mul cs cs)\n    ! print \"after\"\n"
        );
        // The small case admits the inputs and output comfortably, so its
        // failure requires accounting for coefficient arithmetic. The large
        // case reproduces the audit's million-pair budget bypass.
        equivalent(
            &source,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["R0001", "execution limit exhausted", "poly.mul cs cs"],
            },
            &[("FLUX_MAX_WORK", "1500")],
        );
    }
}

#[test]
fn successive_polynomial_calls_cannot_reset_the_host_work_allowance() {
    let source = r#"
<< "poly"
!^ =>
    cs := .. 1z 16z
    ! print # (poly.mul cs cs)
    ! print # (poly.mul cs cs)
"#;
    equivalent(
        source,
        Outcome::Ok("31\n31\n"),
        &[("FLUX_MAX_WORK", "2000")],
    );
    equivalent(
        source,
        Outcome::Fault {
            stdout: "31\n",
            diagnostic: &["R0001", "execution limit exhausted", "poly.mul cs cs"],
        },
        &[("FLUX_MAX_WORK", "800")],
    );
}

#[test]
fn polynomial_evaluation_combination_and_calculus_respect_host_work() {
    for expression in [
        "poly.eval cs 1z",
        "poly.add cs cs",
        "poly.sub cs cs",
        "poly.deriv cs",
        "poly.integ cs",
    ] {
        let source = format!(
            "<< \"poly\"\n!^ =>\n    cs := .. 1z 256z\n    ! print \"before\"\n    answer := {expression}\n    ! print \"after\"\n"
        );
        equivalent(
            &source,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["R0001", "execution limit exhausted", expression],
            },
            &[("FLUX_MAX_WORK", "400")],
        );
    }
}

#[test]
fn polynomial_work_accounts_for_wide_coefficient_arithmetic() {
    equivalent(
        r#"
<< "poly"
!^ =>
    big := ^ 2z 1024n
    cs := [big big]
    ! print "before"
    answer := poly.eval cs big
    ! print "after"
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "execution limit exhausted", "poly.eval cs big"],
        },
        &[("FLUX_MAX_WORK", "256")],
    );
}

#[test]
fn scalar_and_lifted_large_gcd_lcm_and_square_roots_respect_host_work() {
    for expression in [
        "math.gcd big big",
        "math.gcd [big] [big]",
        "math.lcm big big",
        "math.lcm [big] [big]",
        "math.isqrt big",
        "math.isqrt [big]",
    ] {
        // GCD/LCM accept z, whereas isqrt accepts n. A literal isolates
        // their arithmetic charge from the work needed to build a power.
        let domain = if expression.contains("isqrt") {
            "n"
        } else {
            "z"
        };
        let literal = "9".repeat(1234);
        let source = format!(
            "<< \"math\"\n!^ =>\n    big := {literal}{domain}\n    ! print \"before\"\n    answer := {expression}\n    ! print \"after\"\n"
        );
        equivalent(
            &source,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["R0001", "execution limit exhausted", expression],
            },
            &[("FLUX_MAX_WORK", "256")],
        );
    }
}

#[test]
fn scalar_and_lifted_combinatorics_and_fibonacci_respect_host_work() {
    for expression in [
        "math.fact 1000n",
        "math.fact [1000n]",
        "math.perm 2000n 1000n",
        "math.perm [2000n] [1000n]",
        "math.choose 2000n 1000n",
        "math.choose [2000n] [1000n]",
        "math.fib 100000n",
        "math.fib [100000n]",
    ] {
        let source = format!(
            "<< \"math\"\n!^ =>\n    ! print \"before\"\n    answer := {expression}\n    ! print \"after\"\n"
        );
        equivalent(
            &source,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["R0001", "execution limit exhausted", expression],
            },
            &[("FLUX_MAX_WORK", "256")],
        );
    }
}

#[test]
fn growing_number_theory_intermediates_spend_host_work() {
    // Every traversal preflight fits this allowance. The growing products
    // and Fibonacci doubling operands must account for the exhaustion.
    for expression in [
        "math.fact 500n",
        "math.fact [500n]",
        "math.perm 1000n 500n",
        "math.perm [1000n] [500n]",
        "math.choose 500n 250n",
        "math.choose [500n] [250n]",
        "math.fib 10000n",
        "math.fib [10000n]",
    ] {
        let source = format!(
            "<< \"math\"\n!^ =>\n    ! print \"before\"\n    answer := {expression}\n    ! print \"after\"\n"
        );
        equivalent(
            &source,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["R0001", "execution limit exhausted", expression],
            },
            &[("FLUX_MAX_WORK", "1500")],
        );
    }
}

#[test]
fn binomial_reduction_spends_host_work_after_its_products() {
    // The two product trees fit 10,000 units, but the large exact quotient
    // requires additional work after constructing numerator and denominator.
    for expression in ["math.choose 1000n 500n", "math.choose [1000n] [500n]"] {
        let source = format!(
            "<< \"math\"\n!^ =>\n    ! print \"before\"\n    answer := {expression}\n    ! print \"after\"\n"
        );
        equivalent(
            &source,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["R0001", "execution limit exhausted", expression],
            },
            &[("FLUX_MAX_WORK", "10000")],
        );
    }
}

#[test]
fn modular_arithmetic_and_prime_proofs_respect_host_work() {
    for expression in [
        "math.prime 2305843009213693951n",
        "math.prime [2305843009213693951n]",
        "math.factor 2305843009213693951n",
        "math.divisors 2305843009213693951n",
        "math.modpow 2n 340282366920938463463374607431768211455n 170141183460469231731687303715884105727n",
    ] {
        let source = format!(
            "<< \"math\"\n!^ =>\n    ! print \"before\"\n    answer := {expression}\n    ! print \"after\"\n"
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

#[test]
fn successive_number_theory_calls_cannot_reset_the_host_work_allowance() {
    let source = r#"
<< "math"
!^ =>
    ! print (> (math.fact 500n) 0n)
    ! print (> (math.fact 500n) 0n)
"#;
    equivalent(
        source,
        Outcome::Ok("1b\n1b\n"),
        &[("FLUX_MAX_WORK", "7000")],
    );
    equivalent(
        source,
        Outcome::Fault {
            stdout: "1b\n",
            diagnostic: &["R0001", "execution limit exhausted", "math.fact 500n"],
        },
        &[("FLUX_MAX_WORK", "4500")],
    );
}

#[test]
fn scalar_and_lifted_combinatorics_respect_host_iteration_limits() {
    for expression in [
        "math.fact 50n",
        "math.fact [50n]",
        "math.perm 100n 50n",
        "math.perm [100n] [50n]",
        "math.choose 100n 50n",
        "math.choose [100n] [50n]",
    ] {
        let source = format!(
            "<< \"math\"\n!^ =>\n    ! print \"before\"\n    answer := {expression}\n    ! print \"after\"\n"
        );
        equivalent(
            &source,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["R0001", "iteration", expression],
            },
            &[("FLUX_MAX_NUMERIC_ITERATIONS", "10")],
        );
    }
}

#[test]
fn checked_native_arithmetic_preserves_scalar_sequence_and_array_answers() {
    equivalent(
        r#"
<< "math"
<< "poly"
!^ =>
    ! print (math.fact 5n, math.choose 10n 3n, math.perm 10n 3n, math.fib 20n)
    ! print (math.fact [0n 5n 10n])
    ! print (math.choose [5n 10n 20n] [2n 3n 4n])
    ! print (math.perm [5n 10n 20n] [2n 3n 4n])
    ! print (math.fib [0n 1n 10n 20n])
    ns := form [2n 2n] [0n 1n 10n 20n]
    fs := math.fib ns
    ! print (dim fs, ,. fs)
    ! print (,. (math.fact (form [3n] [0n 5n 10n])))
    ! print (poly.mul [1z 2z 3z] [4z 5z], poly.eval [1z 2z 3z] 4z)
    ! print (poly.add [1z 2z] [3z -2z], poly.sub [1z 2z] [3z 2z])
    ! print (poly.deriv [1q 2q 3q], poly.integ [2q 6q])
    ! print (math.prime 97n, math.factor 360n, math.divisors 36n, math.modpow 7n 128n 19n)
"#,
        Outcome::Ok(concat!(
            "(120, 120, 720, 6765)\n",
            "[1 120 3628800]\n[10 120 4845]\n[20 720 116280]\n",
            "[0 1 55 6765]\n([2 2], [0 1 55 6765])\n[1 120 3628800]\n",
            "([4 13 22 15], 57)\n([4], [-2])\n([2 6], [0 2 3])\n",
            "(1b, [2 2 2 3 3 5], [1 2 3 4 6 9 12 18 36], 11)\n",
        )),
        &[],
    );
}
