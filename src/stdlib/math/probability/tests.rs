use super::{Distribution as D, ProbabilityError as E, Work};
use crate::hir_eval::resources::WorkBudget;

fn unlimited(fuel: &WorkBudget) -> Work<'_> {
    Work::new(fuel, usize::MAX)
}

fn near(got: f64, expected: f64) {
    let relative = (got / expected - 1.0).abs();
    assert!(
        relative <= 3e-12,
        "{got:e} != {expected:e} (relative {relative:e})"
    );
}

#[test]
fn support_parameters_and_unavailable_moments_are_distinct() {
    assert_eq!(
        D::Normal { mean: 0.0, sd: 0.0 }.validate(),
        Err(E::BadParams)
    );
    assert_eq!(
        D::Gamma {
            shape: f64::NAN,
            scale: 1.0
        }
        .validate(),
        Err(E::BadParams)
    );
    assert_eq!(D::Poisson { rate: -1.0 }.validate(), Err(E::BadParams));
    assert_eq!(
        D::UniformDiscrete {
            lo: 0,
            hi: i64::MAX
        }
        .validate(),
        Err(E::BadParams)
    );
    assert_eq!(D::Binomial { n: 0, p: 1.0 }.pdf(0.0), Ok(1.0));
    assert_eq!(D::Bernoulli { p: 0.9 }.pdf(0.5), Ok(0.0));
    assert_eq!(D::F { df1: 2.0, df2: 3.0 }.variance(), Err(E::Undefined));
    assert_eq!(D::StudentT { df: 1.0 }.mean(), Err(E::Undefined));
    assert_eq!(D::StudentT { df: 1.5 }.variance(), Err(E::Undefined));
    assert_eq!(
        D::Beta {
            alpha: 0.5,
            beta: 0.5
        }
        .pdf(-1.0),
        Ok(0.0)
    );
    assert_eq!(
        D::Beta {
            alpha: 0.5,
            beta: 0.5
        }
        .pdf(0.0),
        Err(E::Undefined)
    );
    assert_eq!(
        D::Beta {
            alpha: 0.5,
            beta: 1.0
        }
        .pdf(f64::INFINITY),
        Err(E::NonFinite)
    );
    let fuel = WorkBudget::new(usize::MAX);
    let work = &mut unlimited(&fuel);
    assert_eq!(
        D::Normal { mean: 0.0, sd: 1.0 }.quantile(0.0, work),
        Err(E::OutOfRange)
    );
    assert_eq!(
        D::Normal { mean: 0.0, sd: 1.0 }.quantile(-0.1, work),
        Err(E::BadProbability)
    );
    assert_eq!(D::Poisson { rate: 0.0 }.quantile(1.0, work), Ok(0.0));
    assert_eq!(D::Geometric { p: 1.0 }.quantile(1.0, work), Ok(1.0));
    assert_eq!(
        D::UniformDiscrete { lo: -2, hi: 2 }.quantile(1.0, work),
        Ok(2.0)
    );
}

#[test]
fn cdf_and_quantile_match_exact_identities() {
    let fuel = WorkBudget::new(usize::MAX);
    let work = &mut unlimited(&fuel);
    let x = 10.0;
    let exponent = -5.0;
    let expected_normal_tail = 7.619_853_024_160_526e-24;
    near(
        D::Normal { mean: 0.0, sd: 1.0 }.survival(x, work).unwrap(),
        expected_normal_tail,
    );
    near(
        D::Gamma {
            shape: 1.0,
            scale: 2.0,
        }
        .survival(x, work)
        .unwrap(),
        libm::exp(exponent),
    );
    near(
        D::ChiSquare { df: 2.0 }.survival(x, work).unwrap(),
        libm::exp(exponent),
    );
    near(
        D::Exponential { rate: 0.5 }.survival(x, work).unwrap(),
        libm::exp(exponent),
    );
    near(
        D::F { df1: 2.0, df2: 6.0 }.survival(3.0, work).unwrap(),
        0.125,
    );
    near(
        D::Beta {
            alpha: 4.0,
            beta: 1.0,
        }
        .cdf(0.5, work)
        .unwrap(),
        1.0 / 16.0,
    );
    near(
        D::Geometric { p: 0.25 }.survival(5.9, work).unwrap(),
        0.75_f64.powi(5),
    );
    near(
        D::Poisson { rate: 5.0 }.cdf(2.9, work).unwrap(),
        18.5 * libm::exp(exponent),
    );
    near(
        D::UniformDiscrete { lo: -4, hi: 4 }.cdf(0.1, work).unwrap(),
        5.0 / 9.0,
    );
    near(
        D::UniformDiscrete { lo: -4, hi: 4 }.variance().unwrap(),
        20.0 / 3.0,
    );
    near(
        D::StudentT { df: 1.0 }.survival(1e300, work).unwrap(),
        1e-300 / std::f64::consts::PI,
    );
    near(
        D::StudentT { df: 1.0 }.quantile(0.95, work).unwrap(),
        libm::tan(0.45 * std::f64::consts::PI),
    );
    near(
        D::Normal { mean: 0.0, sd: 1.0 }
            .quantile(expected_normal_tail, work)
            .unwrap(),
        -x,
    );
    near(
        D::Exponential { rate: 1e300 }.pdf(1e-297).unwrap(),
        5.075_958_897_549_457e-135,
    );
}

#[test]
fn far_gamma_tails_do_not_use_the_rounded_complement_or_stall_near_the_mode() {
    let fuel = WorkBudget::new(usize::MAX);
    let work = &mut unlimited(&fuel);
    let small = D::Gamma {
        shape: 0.1,
        scale: 1.0,
    };
    near(small.cdf(1e-150, work).unwrap(), 1e-15 / libm::tgamma(1.1));
    let tiny = D::Gamma {
        shape: 1e-100,
        scale: 1.0,
    };
    // lim_{a→0} Q(a,.5)/a = E1(.5), independent high-precision integral.
    near(
        tiny.survival(0.5, work).unwrap(),
        5.597_735_947_761_608e-101,
    );
    let large = D::Gamma {
        shape: 1e8,
        scale: 1.0,
    };
    // 75-digit integral in standardized coordinates, scaled at each endpoint.
    near(
        large.cdf(99_950_000.0, work).unwrap(),
        2.854_642_139_958_636e-7,
    );
    near(
        large.survival(100_260_000.0, work).unwrap(),
        4.443_279_365_057_026_5e-149,
    );
}

#[test]
fn discrete_quantile_crossings_and_neighbor_probabilities() {
    let fuel = WorkBudget::new(usize::MAX);
    let work = &mut unlimited(&fuel);
    for (d, expected, atom) in [
        (D::Binomial { n: 4, p: 0.5 }, 2.0, 0.6875_f64),
        (D::Binomial { n: 5, p: 0.75 }, 2.0, 0.103_515_625_f64),
        (D::Geometric { p: 0.5 }, 6.0, 0.984_375),
        (D::Bernoulli { p: 0.25 }, 0.0, 0.75),
        (D::UniformDiscrete { lo: 11, hi: 14 }, 12.0, 0.5),
    ] {
        let next = f64::from_bits(atom.to_bits() + 1);
        assert_eq!(d.quantile(atom, work), Ok(expected));
        assert_eq!(d.quantile(next, work), Ok(expected + 1.0));
    }
}

#[test]
fn uniform_quantile_retains_small_balances_between_huge_endpoints() {
    let lo = -1e300_f64;
    let hi = f64::from_bits((-lo).to_bits() - 1);
    let d = D::Uniform { lo, hi };
    assert_eq!(d.mean(), Ok((hi + lo) * 0.5));
    let fuel = WorkBudget::new(usize::MAX);
    let work = &mut unlimited(&fuel);
    assert_eq!(d.quantile(0.5, work), d.mean());
    let overflow = D::Uniform {
        lo: -f64::MAX,
        hi: f64::MAX,
    };
    assert_eq!(overflow.quantile(0.5, work), Ok(0.0));
    near(overflow.pdf(0.0).unwrap(), 0.5 / f64::MAX);
}

#[test]
fn probability_evaluation_charges_actual_work_and_numeric_iterations() {
    let norm = D::Normal { mean: 0.0, sd: 1.0 };
    let gamma = D::Gamma {
        shape: 10.0,
        scale: 1.0,
    };
    let fuel = WorkBudget::new(1);
    let work = &mut Work::new(&fuel, 1);
    assert_eq!(norm.cdf(0.0, work), Ok(0.5));
    assert_eq!(norm.cdf(0.0, work), Err(E::WorkLimit));

    let fuel = WorkBudget::new(100);
    let work = &mut Work::new(&fuel, 1);
    assert_eq!(gamma.cdf(10.0, work), Err(E::IterationLimit));
    assert_eq!(fuel.remaining(), 98);

    let fuel = WorkBudget::new(100);
    let work = &mut Work::new(&fuel, 0);
    assert_eq!(
        D::Uniform { lo: 0.0, hi: 2.0 }.quantile(0.25, work),
        Ok(0.5)
    );
    assert_eq!(norm.quantile(0.35, work), Err(E::IterationLimit));
}

#[test]
fn beta_tail_limits_are_stable_at_tiny_and_stiff_shape_parameters() {
    let fuel = WorkBudget::new(usize::MAX);
    let work = &mut unlimited(&fuel);
    let small = D::Beta {
        alpha: 1e-50,
        beta: 10.0,
    };
    // High precision regularized beta integral, not 1 - rounded CDF.
    near(
        small.survival(0.001, work).unwrap(),
        4.087_769_052_982_408e-50,
    );
    near(
        small.survival(0.05, work).unwrap(),
        5.750_748_048_098_658e-51,
    );
    let large = D::Beta {
        alpha: 720_000_000.0,
        beta: 1e9,
    };
    near(
        large.cdf(0.418_295_406_688_575_95, work).unwrap(),
        2.534_767_605_237_9e-149,
    );
    assert_eq!(
        D::F {
            df1: 1e12,
            df2: 1e12
        }
        .quantile(0.5, work),
        Ok(1.0)
    );
    assert_eq!(
        D::Beta {
            alpha: 1e20,
            beta: 1e20
        }
        .quantile(0.5, work),
        Ok(0.5)
    );
}
