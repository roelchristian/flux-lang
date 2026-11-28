#!/usr/bin/env python3
"""Cross-check Flux Statistica against independent statistical calculations.

Uses Python's standard library, exact rational arithmetic and analytically
derived distribution identities. Runs each checked HIR batch with optimized
and generic execution, and compares their text output before checking values.
"""
import argparse
from collections.abc import Callable
from dataclasses import dataclass
from decimal import Decimal, localcontext
from fractions import Fraction
import math
import os
from pathlib import Path
from random import Random
from statistics import NormalDist
import subprocess
from tempfile import TemporaryDirectory


def q(x):
    x = Fraction(x)
    if x.denominator == 1:
        return f"{x.numerator}q"
    return f"(/ {x.numerator}q {x.denominator}q)"


def r(x):
    if not math.isfinite(x):
        raise ValueError(f"not a finite Flux literal: {x}")
    return f"{float(x)!r}r"


def seq(items, render):
    return "[" + " ".join(map(render, items)) + "]"


@dataclass(frozen=True)
class Case:
    expression: str
    matches: Callable[[str], bool]
    expected: str


def text(expression, expected):
    return Case(expression, lambda actual: actual == expected, expected)


def numeric(expression, expected, *, optional=False, result=False, real=False,
            rel_tol=3e-12, abs_tol=0.0):
    prefix = ("ok " if result else "") + ("?1 " if optional else "")

    def check(actual):
        if not actual.startswith(prefix):
            return False
        value = actual[len(prefix):]
        try:
            if real:
                value = float(value)
                return math.isfinite(value) and math.isclose(
                    value, expected, rel_tol=rel_tol, abs_tol=abs_tol)
            return Fraction(value) == expected
        except (ValueError, ZeroDivisionError):
            return False

    return Case(expression, check, prefix + repr(expected))


def stats(xs):
    """Independent exact mean, sum of squared deviations, and sorted order."""
    center = sum(xs, Fraction()) / len(xs)
    return center, sum((x - center)**2 for x in xs), sorted(xs)


def covariance(xs, ys):
    """Two centered reductions over exact mathematical values, no subtraction
    of nearly equal products and no online updates."""
    xbar = sum(xs, Fraction()) / len(xs)
    ybar = sum(ys, Fraction()) / len(ys)
    return sum((x - xbar) * (y - ybar) for x, y in zip(xs, ys, strict=True))


def quantile(xs, p):
    """Definition of the linear (R-7) quantile on an exact ordered sample."""
    ordered = sorted(xs)
    h = p * (len(ordered) - 1)
    i = math.floor(h)
    f = h - i
    return (1 - f) * ordered[i] + f * ordered[min(i + 1, len(ordered) - 1)]


def square_root(x):
    """Round a nonnegative exact value to binary64 after taking its square
    root; intermediate moments may be outside binary64."""
    x = Fraction(x)
    with localcontext() as context:
        context.prec = 100
        return float((Decimal(x.numerator) / Decimal(x.denominator)).sqrt())


def binomial(n, p):
    p = Fraction(p)
    return [math.comb(n, k) * p**k * (1 - p)**(n - k) for k in range(n + 1)]


def poisson_mass(rate, k):
    # Analytic log-space PMF, not a recurrence or incomplete gamma routine.
    return math.exp(k * math.log(rate) - math.lgamma(k + 1) - rate)


def poisson_tail(rate, k):
    # Only called on the small upper tail, where a bounded explicit sum is
    # a high-accuracy independent check of incomplete-gamma algorithms.
    return math.fsum(poisson_mass(rate, i) for i in range(k + 1, k + 500))


def gamma_integer_cdf_sf(k, x):
    terms = [x**i / math.factorial(i) for i in range(k)]
    upper = math.exp(-x) * math.fsum(terms)
    if x < 1:
        # Positive lower-tail series: exp(-x) * sum_{i>=k} x**i / i!.
        term = math.exp(-x) * x**k / math.factorial(k)
        lower = [term]
        for i in range(k + 1, k + 60):
            term *= x / i
            lower.append(term)
        return math.fsum(lower), upper
    return 1 - upper, upper


def beta_integer_cdf_sf(a, b, x):
    # For integer shapes I_x(a,b) is a binomial tail. Summing disjoint
    # ranges directly avoids cancellation and checks tiny survival values.
    mass = binomial(a + b - 1, x)
    return float(sum(mass[a:])), float(sum(mass[:a]))


def existing_cases(rng):
    """Versioned prelude semantics must remain stable alongside qualified APIs."""
    xs = [Fraction(rng.randrange(-100, 100), rng.randrange(1, 17))
          for _ in range(rng.randrange(1, 18))]
    values = seq(xs, q)
    center, ss, _ = stats(xs)
    p = Fraction(rng.randrange(101), 100)
    yield numeric(f"avg {values}", center, optional=True)
    yield numeric(f"med {values}", quantile(xs, Fraction(1, 2)), optional=True)
    yield numeric(f"var {values}", ss / len(xs), optional=True)
    yield numeric(f"sd {values}", math.sqrt(ss / len(xs)), optional=True, real=True)
    yield numeric(f"pct {q(100 * p)} {values}", quantile(xs, p), optional=True)


def value_sequence(expression, expected, *, real=False, optional=False,
                   rel_tol=3e-12, abs_tol=0., shape=None):
    """Compare a sequence of numbers or of tagged optionals structurally."""
    prefix = "" if shape is None else f"array {seq(shape, str)} "
    expected_list = list(expected)

    def check(actual):
        if not actual.startswith(prefix + "[") or not actual.endswith("]"):
            return False
        items = iter(actual[len(prefix) + 1:-1].split())
        for item in expected_list:
            tag = ""
            if optional:
                if item is None:
                    if next(items, "") != "?0":
                        return False
                    continue
                if next(items, "") != "?1":
                    return False
                tag = "?1 "
            spec = numeric("", item, real=real, optional=optional,
                           rel_tol=rel_tol, abs_tol=abs_tol)
            if not spec.matches(tag + next(items, "")):
                return False
        return next(items, None) is None

    return Case(expression, check, f"{prefix}{expected_list!r}")


def ranks(xs):
    """Average ranks under ties, using exact ordinal counts instead of sort."""
    return [sum(y < x for y in xs) + Fraction(1 + sum(y == x for y in xs), 2)
            for x in xs]


def correlation(xs, ys):
    xy = covariance(xs, ys)
    xx, yy = stats(xs)[1], stats(ys)[1]
    if not xx or not yy:
        return None
    return math.copysign(square_root(xy**2 / (xx*yy)), xy)


def weighted_quantile(xs, w, p):
    entries = sorted((x, a) for x, a in zip(xs, w, strict=True) if a)
    threshold = p * sum(w)
    cumulative = 0
    for x, a in entries:
        cumulative += a
        if cumulative >= threshold:
            return x
    raise AssertionError("fixture requires a positive weight")


def describe_sample(xs, ys, ws, real):
    render = r if real else q
    values, other, weights = (seq(v, render) for v in (xs, ys, ws))
    n = len(xs)
    mx, xx, _ = stats(xs)
    cxy = covariance(xs, ys)
    p = Fraction(5, 16)  # dyadic so both literal domains make identical choices
    mw = sum(a*x for a, x in zip(ws, xs, strict=True)) / sum(ws)
    vw = sum(a*(x-mw)**2 for a, x in zip(ws, xs, strict=True)) / sum(ws)
    k = min(n, 3)
    median = quantile(xs, Fraction(1, 2))
    for op, expected in (
        (f"stat.mean {values}", mx),
        (f"stat.median {values}", median),
        (f"stat.var {values}", xx/n),
        (f"stat.vars {values}", xx/(n-1)),
        (f"stat.quantile {render(p)} {values}", quantile(xs, p)),
        (f"stat.mad {values}", quantile([abs(x - median) for x in xs], Fraction(1, 2))),
        (f"stat.iqr {values}", quantile(xs, Fraction(3, 4)) - quantile(xs, Fraction(1, 4))),
        (f"stat.cov {values} {other}", cxy/n),
        (f"stat.covs {values} {other}", cxy/(n-1)),
        (f"stat.wmean {weights} {values}", mw),
        (f"stat.wvar {weights} {values}", vw),
        (f"stat.wquantile {render(p)} {weights} {values}", weighted_quantile(xs, ws, p)),
    ):
        yield numeric(op, float(expected) if real else expected, real=real, optional=True,
                      rel_tol=3e-11)
    for name, source, result in (
        ("sd", values, square_root(xx/n)),
        ("sds", values, square_root(xx/(n-1))),
        ("cor", f"{values} {other}", correlation(xs, ys)),
        ("spearman", f"{values} {other}", correlation(ranks(xs), ranks(ys))),
        ("skew", values, float(sum((x-mx)**3 for x in xs) / n) / square_root((xx/n)**3)),
        ("kurt", values, float((sum((x-mx)**4 for x in xs)/n) / (xx/n)**2 - 3)),
    ):
        expression = f"stat.{name} {source}"
        if result is None:
            yield text(expression, "?0")
        else:
            yield numeric(expression, result, real=True, optional=True,
                          rel_tol=2e-10, abs_tol=2e-13)
    windows = [xs[i:i+k] for i in range(n-k+1)]
    for op, expected in (
        ("rollsum", [sum(w) for w in windows]),
        ("rollmean", [stats(w)[0] for w in windows]),
        ("rollvar", [stats(w)[1]/k for w in windows]),
    ):
        yield value_sequence(f"stat.{op} {k}n {values}", expected, real=real)
    yield value_sequence(
        f"stat.rollcor {k}n {values} {other}",
        [correlation(window, ys[i:i+k]) for i, window in enumerate(windows)],
        real=True, optional=True, abs_tol=1e-13,
    )
    alpha = Fraction(3, 8)
    smoothed = [xs[0]]
    for x in xs[1:]:
        estimate = alpha*x + (1-alpha)*smoothed[-1]
        smoothed.append(Fraction(float(estimate)) if real else estimate)
    yield value_sequence(f"stat.ewma {render(alpha)} {values}", smoothed, real=real)


def statistic_cases(rng):
    def samples():
        count = rng.randrange(4, 17)
        for num in (count, count):
            values = [Fraction(rng.randrange(-60, 60), 2 ** rng.randrange(1, 5))
                      for _ in range(num)]
            if len(set(values)) == 1:
                values[-1] += 1
            yield values
        yield [Fraction(rng.randrange(1, 13), 4) for _ in range(count)]

    xs, ys, ws = samples()
    yield from describe_sample(xs, ys, ws, real=False)
    yield from describe_sample(xs, ys, ws, real=True)


def statistic_boundaries():
    # Degree-of-freedom and undefined answers are mathematical absence, not
    # substituted zeroes or fatal diagnostics.
    for expression in (
        "stat.mean empty", "stat.median empty", "stat.var empty", "stat.vars [3q]",
        "stat.sds [3q]", "stat.skew [3q 3q]", "stat.kurt [0r 0r]",
        "stat.cor [0r 0r] [1r 2r]", "stat.spearman [0q 0q] [1q 2q]",
        "stat.wmean [0r 0r] [1r 2r]", "stat.wvar [0q 0q] [1q 2q]",
        "stat.wquantile 0q [0q 0q] [1q 2q]",
    ):
        yield text(expression, "?0")
    for op in ("rollsum", "rollmean", "rollvar"):
        yield text(f"stat.{op} 4n [1q 2q]", "[]")
    yield text("stat.ewma 0.5q empty", "[]")
    yield text("stat.rollcor 1n [2r 3r] [3r 4r]", "[?0 ?0]")
    for domain in ("q", "r"):
        for p, value in ((0., 2), (.1, 2), (.5, 3), (1., 3)):
            # Exclude the zero-weight −20 even when p=0; keep numeric order.
            yield numeric(
                f"stat.wquantile {p}{domain} [3{domain} 0{domain} 2{domain}] [3{domain} -20{domain} 2{domain}]",
                value, optional=True, real=domain == "r",
            )
    # Wide exact offset is far beyond the precision of a binary64 conversion.
    origin = 10**75
    xs = seq([origin + j for j in (-3, -1, 1, 3)], q)
    yield numeric(f"stat.var {xs}", Fraction(5), optional=True)
    yield numeric(f"stat.sd {xs}", math.sqrt(5), real=True, optional=True)
    yield numeric(f"stat.cov {xs} {xs}", Fraction(5), optional=True)
    # Halfway averaging avoids intermediate overflow. The dataset really is
    # symmetric in binary64; no tiny absolute tolerance may mask an incorrect mean.
    sym = "[-1e308r 1e308r]"
    yield numeric(f"stat.mean {sym}", 0., real=True, optional=True)
    yield numeric(f"stat.median {sym}", 0., real=True, optional=True)
    yield numeric(f"stat.sd {sym}", 1e308, real=True, optional=True)
    yield numeric(f"stat.cor {sym} {sym}", 1., real=True, optional=True)

    yield numeric("stat.mean [1.25d 2.75d 9.50d]", Fraction(9, 2), optional=True)
    yield numeric("stat.wmean [1.0d 2.0d] [1.20d 3.60d]", Fraction(14, 5), optional=True)
    yield text('stat.mode ["red" "blue" "blue" "red" "green"]', "[red blue]")
    yield text('stat.freq ["red" "blue" "blue" "red" "green"]',
               "[(red, 2) (blue, 2) (green, 1)]")
    yield text("stat.freq [(1q,?1 2q) (1q,?1 2q) (3q,?0)]",
               "[((1, ?1 2), 2) ((3, ?0), 1)]")

    # Stable ordinal ranks: tied observations differ between Spearman and raw Pearson.
    x = list(map(Fraction, [1, 1, 3, 9, 10, 10]))
    y = list(map(Fraction, [4, 1, 9, 8, 10, 15]))
    yield numeric(f"stat.spearman {seq(x, q)} {seq(y, q)}", correlation(ranks(x), ranks(y)),
                  real=True, optional=True)
    yield numeric("stat.quantile 1q .value table", Fraction(7), optional=True)
    yield numeric("stat.mean .value table", Fraction(4), optional=True)
    yield numeric("@ (@ &stat.quantile 0.75q) [0q 2q 9q]", Fraction(11, 2), optional=True)
    yield numeric("@ centered [2r 6r 8r]", 16/3, real=True, optional=True)
    yield numeric("stat.mean densepart", Fraction(4), optional=True)
    yield value_sequence("stat.rollsum 2n densepart", [5, 11])
    yield numeric("@ densemean densepart", Fraction(4), optional=True)


def probability_cases():
    def evaluate(distribution, points, mean, variance):
        target = f"(unbox {distribution})"
        for at, pdf, cdf, sf in points:
            for op, expected in (("pdf", pdf), ("cdf", cdf), ("sf", sf)):
                yield numeric(f"dist.{op} {target} {r(at)}", expected, result=True,
                              real=True, rel_tol=2e-10)
        for op, expected in (("mean", mean), ("var", variance)):
            if expected is not None:
                yield numeric(f"dist.{op} {target}", expected, result=True, real=True)

    # Independently computed tails, not 1-CDF; significant tails down to
    # 1e-200 must not round to zero just because the complementary CDF is 1.
    normal = NormalDist(3, 2)
    zscores = (-22, -10, -2, 0, 1, 9, 22, 35)
    normal_source = "dist.normal 3r 2r"
    yield from evaluate(normal_source, (
        (3 + 2*z, math.exp(-z*z / 2) / (2 * math.sqrt(2*math.pi)),
         math.erfc(-z / math.sqrt(2)) / 2, math.erfc(z / math.sqrt(2)) / 2)
        for z in zscores
    ), 3, 4)
    for p in (1e-120, 1e-18, 0.001, 0.25, 0.5, 0.9, 1 - 2**-52):
        yield numeric(f"dist.quantile (unbox {normal_source}) {r(p)}",
                      normal.inv_cdf(p), result=True, real=True, rel_tol=2e-10)

    uniform = "dist.uniform -4r 6r"
    yield from evaluate(uniform, (
        (x, 0.1 if -4 <= x <= 6 else 0.0, min(1., max(0., (x + 4)/10)),
         min(1., max(0., (6 - x)/10)))
        for x in (-9, -4, -1, 1, 6, 9)
    ), 1., 100/12)
    for p in (0., 0.5, 1.):
        yield numeric(f"dist.quantile (unbox {uniform}) {r(p)}", -4 + 10*p,
                      result=True, real=True)

    lo, hi = -1e300, math.nextafter(1e300, 0.)
    midpoint = float((Fraction(lo) + Fraction(hi)) / 2)
    symmetric = f"(unbox dist.uniform {r(lo)} {r(hi)})"
    yield numeric(f"dist.mean {symmetric}", midpoint, result=True, real=True, rel_tol=0)
    yield numeric(f"dist.quantile {symmetric} 0.5r", midpoint, result=True, real=True, rel_tol=0)

    exponential = "dist.exponential 0.25r"
    yield from evaluate(exponential, (
        (x, 0.25 * math.exp(-x/4) if x >= 0 else 0.,
         -math.expm1(-x/4) if x >= 0 else 0., math.exp(-x/4) if x >= 0 else 1.)
        for x in (-3, 0, 2**-35, 4, 400, 2000)
    ), 4., 16.)
    for p in (1e-20, .63, 1. - 2**-50):
        yield numeric(f"dist.quantile (unbox {exponential}) {r(p)}",
                      -4*math.log1p(-p), result=True, real=True, rel_tol=2e-9)

    gamma = "dist.gamma 4r 2r"
    yield from evaluate(gamma, (
        (x, (x/2)**3 * math.exp(-x/2) / 12, *gamma_integer_cdf_sf(4, x/2))
        for x in (0, 1e-10, .5, 3, 15, 100, 500)
    ), 8., 16.)
    chisq = "dist.chisq 10r"
    yield from evaluate(chisq, (
        (x, (x/2)**4 * math.exp(-x/2) / 48, *gamma_integer_cdf_sf(5, x/2))
        for x in (0, 1e-12, .5, 3, 15, 100, 500)
    ), 10., 20.)

    # Reference at the difficult large-shape transition. The fixed number
    # was independently calculated with 60-digit regularized gammainc and
    # cross-checked via SciPy; neither dependency is needed to run the oracle.
    central_gamma = "(unbox dist.gamma 499999r 1r)"
    yield numeric(f"dist.cdf {central_gamma} 499999r", 0.50018806338466898336,
                  result=True, real=True, rel_tol=1e-10)
    yield numeric(f"dist.cdf {central_gamma} 498836.4828013249r", .05,
                  result=True, real=True, rel_tol=2e-10)
    yield numeric("dist.quantile (unbox dist.beta 1e10r 1e10r) 0.5r", .5,
                  result=True, real=True, rel_tol=0)
    yield numeric("dist.quantile (unbox dist.f 1e10r 1e10r) 0.5r", 1.,
                  result=True, real=True, rel_tol=0)

    beta = "dist.beta 3r 4r"
    def beta_formula(x):
        p = Fraction(x)
        return x, float(60 * p**2 * (1-p)**3), *beta_integer_cdf_sf(3, 4, p)
    yield from evaluate(beta, map(beta_formula, (0., 1e-20, .25, .5, .875, 1 - 2**-42, 1.)),
                        3/7, 3*4 / (7*7*8))
    # Beta(1,5) quantile is explicit and tests tiny x without subtracting
    # two nearly equal reals in the reference.
    for p in (1e-30, .125, .77, 1 - 2**-46):
        yield numeric(f"dist.quantile (unbox dist.beta 1r 5r) {r(p)}",
                      -math.expm1(math.log1p(-p)/5), result=True, real=True,
                      rel_tol=2e-9)

    student = "dist.t 1r"
    def cauchy(x):
        lo = 0.5 if x == 0 else math.atan(1/abs(x))/math.pi
        cdf, sf = (lo, 1 - lo) if x <= 0 else (1 - lo, lo)
        return x, 1/(math.pi * (1 + x*x)), cdf, sf
    yield from evaluate(student, map(cauchy, (-2**40, -9, -1, 0, 1, 9, 2**40)),
                        None, None)
    t3 = "(unbox dist.t 3r)"
    yield numeric(f"dist.mean {t3}", 0., result=True, real=True)
    yield numeric(f"dist.var {t3}", 3., result=True, real=True)
    for p in (1e-30, .2, .5, .8, 1 - 2**-47):
        x = 0. if p == .5 else math.copysign(
            1/math.tan(math.pi * min(p, 1-p)), p - .5)
        yield numeric(f"dist.quantile (unbox {student}) {r(p)}", x,
                      result=True, real=True, rel_tol=2e-9)

    # F(2,6) corresponds to the power transform of a uniform variate,
    # giving elementary CDF, density and inverse formulas.
    f_source = "dist.f 2r 6r"
    yield from evaluate(f_source, (
        (x, (1 + x/3)**-4, -math.expm1(-3*math.log1p(x/3)), (1 + x/3)**-3)
        for x in (0., 1e-18, 0.5, 2., 70., 1e20)
    ), 1.5, 6.75)
    for p in (1e-20, .05, .75, 1 - 2**-47):
        yield numeric(f"dist.quantile (unbox {f_source}) {r(p)}",
                      3*math.expm1(-math.log1p(-p)/3), result=True, real=True,
                      rel_tol=2e-9)

    discrete = (
        ("dist.duniform -3z 5z", -3, [Fraction(1, 9)]*9, 1, 80/12),
        ("dist.bernoulli 0.625r", 0, [Fraction(3, 8), Fraction(5, 8)], 5/8, 15/64),
        ("dist.binomial 39n 0.125r", 0, binomial(39, Fraction(1, 8)), 39/8, 39*7/64),
    )
    for source, lower, mass, mean, variance in discrete:
        def pmf_cdf(k):
            j = math.floor(k) - lower
            split = min(max(j+1, 0), len(mass))
            pmf = mass[j] if 0 <= j < len(mass) and k == int(k) else 0
            return k, float(pmf), float(sum(mass[:split])), float(sum(mass[split:]))

        indices = sorted({
            lower - 1, lower - 0.5, lower, lower + 0.5,
            lower + (len(mass) - 1)//2, lower + len(mass) - 2,
            lower + len(mass) - 1, lower + len(mass)
        })
        yield from evaluate(source, map(pmf_cdf, indices), mean, variance)
        for p in (.03, .2501, .67, .999):
            cumulative = Fraction()
            for index, density in enumerate(mass, start=lower):
                cumulative += density
                if cumulative >= Fraction(p):
                    break
            yield numeric(f"dist.quantile (unbox {source}) {r(p)}", index, result=True, real=True)

    rate = 12.5
    poisson = "dist.poisson 12.5r"
    yield from evaluate(poisson, (
        (k, poisson_mass(rate, int(k)) if k >= 0 and k == int(k) else 0.,
         math.fsum(poisson_mass(rate, i) for i in range(math.floor(k)+1)),
         poisson_tail(rate, math.floor(k)))
        for k in (-1, 0, .5, 5, 12, 40, 100, 210)
    ), rate, rate)
    for p in (.01, .5, .999999):
        for k in range(100):
            if p <= math.fsum(poisson_mass(rate, i) for i in range(k+1)):
                break
        yield numeric(f"dist.quantile (unbox {poisson}) {r(p)}", k, result=True, real=True)

    geometric = "dist.geometric 0.25r"
    yield from evaluate(geometric, (
        (k, .25*.75**(int(k)-1) if k >= 1 and k == int(k) else 0.,
         -math.expm1(max(0, math.floor(k))*math.log(.75)), .75**max(0, math.floor(k)))
        for k in (-1, 0, 1, 1.5, 4, 20, 100, 900)
    ), 4., 12.)
    for p in (.1, .4, .7, 1 - 2**-47):
        yield numeric(f"dist.quantile (unbox {geometric}) {r(p)}",
                      max(1, math.ceil(math.log1p(-p)/math.log(.75))), result=True, real=True)


def atom_quantiles():
    """Small exact dyadic CDF jumps, and the very next binary64 above them."""
    def check_atoms(distribution, cdf_jumps):
        for k, cumulative in cdf_jumps:
            p = float(cumulative)
            if not 0. < p < 1. or Fraction(p) != cumulative:
                continue
            for probability, expected in ((p, k), (math.nextafter(p, 1.0), k+1)):
                expression = f"dist.quantile (unbox {distribution}) {r(probability)}"
                yield numeric(expression, expected, result=True, real=True, rel_tol=0)

    for p in (Fraction(1, 8), Fraction(1, 4), Fraction(1, 2), Fraction(3, 4)):
        for n in (2, 3, 4, 5, 8, 12):
            mass = binomial(n, p)
            cdf_jumps = [(k, sum(mass[:k+1])) for k in range(n)]
            yield from check_atoms(f"dist.binomial {n}n {r(p)}", cdf_jumps)
        cdf_jumps = [(k, 1-(1-p)**k) for k in range(1, 15)]
        yield from check_atoms(f"dist.geometric {r(p)}", cdf_jumps)
    yield from check_atoms("dist.bernoulli 0.625r", [(0, Fraction(3, 8))])
    yield from check_atoms("dist.duniform -3z 4z", [(k, Fraction(k+4, 8)) for k in range(-3, 4)])


def strip_tag(case, tag):
    return Case(case.expression,
                lambda actual: actual.startswith(tag) and case.matches(actual[len(tag):]),
                tag + case.expected)


def tuple_list(expression, expected, *, real=False):
    description = "[" + " ".join(f"({', '.join(map(str, t))})" for t in expected) + "]"
    if not real:
        return text(expression, description)

    def check(line):
        if not (line.startswith("[(") and line.endswith(")]")):
            return not expected and line == "[]"
        try:
            actual = [tuple(map(float, item.split(", ")))
                      for item in line[2:-2].split(") (")]
            return len(actual) == len(expected) and all(
                len(x) == len(y) and all(math.isclose(a, b, rel_tol=2e-12, abs_tol=0.)
                                        for a, b in zip(x, y, strict=True))
                for x, y in zip(actual, expected, strict=True))
        except ValueError:
            return False

    return Case(expression, check, description)


def additional_statistics():
    xs = list(map(Fraction, [5, 2, 3, 5, 2]))
    mx, xx, ordered = stats(xs)
    sd = square_root(xx / len(xs))
    for domain in ("q", "r"):
        real = domain == "r"
        values = seq(xs, r if real else q)
        for op, expected in (
            ("mode", [5, 2]),
            ("rank", ranks(xs)),
            ("cumsum", [sum(xs[:i]) for i in range(1, len(xs)+1)]),
            ("cummean", [stats(xs[:i])[0] for i in range(1, len(xs)+1)]),
            ("cumvar", [stats(xs[:i])[1]/i for i in range(1, len(xs)+1)]),
            ("cummin", [min(xs[:i]) for i in range(1, len(xs)+1)]),
            ("cummax", [max(xs[:i]) for i in range(1, len(xs)+1)]),
            ("center", [x-mx for x in xs]),
            ("rollmin 3n", [min(xs[i:i+3]) for i in range(len(xs)-2)]),
            ("rollmax 3n", [max(xs[i:i+3]) for i in range(len(xs)-2)]),
            ("diff 2n", [x-y for x, y in zip(xs[2:], xs)]),
        ):
            yield value_sequence(f"stat.{op} {values}", expected, real=real and op != "rank")
        for op, expected, approx in (
            ("scale", [float(x)/sd for x in xs], True),
            ("standardize", [float(x-mx)/sd for x in xs], True),
            ("normalize", [(x-ordered[0])/(ordered[-1]-ordered[0]) for x in xs], real),
        ):
            yield strip_tag(value_sequence(f"stat.{op} {values}", expected, real=approx), "?1 ")
        yield value_sequence(f"stat.lag 2n {values}", [None, None, *xs[:3]],
                             optional=True, real=real)
        yield value_sequence(f"stat.lead 2n {values}", [*xs[2:], None, None],
                             optional=True, real=real)
        yield tuple_list(f"stat.freq {values}", [(5, 2), (2, 2), (3, 1)], real=real)
        yield tuple_list(f"stat.histogram 3n {values}", [(2, 3, 2), (3, 4, 1), (4, 5, 2)],
                         real=real)
        p = "25" + domain
        yield numeric(f"stat.percentile {p} {values}", quantile(xs, Fraction(1, 4)),
                      optional=True, real=real)
        prod = sum((x-mx)*(y-mx) for x, y in zip(xs[2:], xs))
        yield numeric(f"stat.autocov 2n {values}", prod/len(xs), optional=True, real=real)
        yield numeric(f"stat.autocor 2n {values}", float(prod/xx), optional=True, real=True)


def dense(rows):
    if rows and isinstance(rows[0], list):
        shape = [len(rows), len(rows[0])]
        cells = [x for row in rows for x in row]
    else:
        shape = [len(rows)]
        cells = rows
    return f"form {seq(shape, lambda n: f'{n}n')} {seq(cells, r)}"


def weighted_fit(rows, ys, weights):
    """QR-independent exact solution of the normal equations and their
    inverse. The oracle uses small, well-conditioned design matrices."""
    width = len(rows[0])
    cols = list(zip(*rows, strict=True))

    def weighted_dot(xs, ys):
        return sum((Fraction(a)*b*w for a, b, w in zip(xs, ys, weights, strict=True)),
                   Fraction())

    augmented = [
        [weighted_dot(col, other) for other in cols] +
        [Fraction(i == j) for j in range(width)] + [weighted_dot(col, ys)]
        for i, col in enumerate(cols)
    ]
    for i in range(width):
        row = augmented[i]
        pivot = row[i]
        assert pivot
        row[:] = [x/pivot for x in row]
        for j in range(width):
            if j != i:
                factor = augmented[j][i]
                augmented[j][:] = [x-factor*y for x, y in zip(augmented[j], row, strict=True)]
    coeffs = [row[-1] for row in augmented]
    fit = [sum(beta*x for beta, x in zip(coeffs, row, strict=True)) for row in rows]
    errors = [y-f for y, f in zip(ys, fit, strict=True)]
    rss = weighted_dot(errors, errors)
    ybar = weighted_dot(ys, [1]*len(ys)) / sum(weights)
    tss = weighted_dot([y-ybar for y in ys], [y-ybar for y in ys])
    df = sum(w > 0 for w in weights) - width
    error = [square_root(rss / df * augmented[i][width + i]) for i in range(width)] if df else None
    return coeffs, fit, errors, width, rss, (1-rss/tss if tss else None), df, error


def regression_fixture():
    source = ['<< "reg";', 'unbox(x) := ^= x { _ : ?! ?0; };', 'tol := 1e-12r;']
    cases = []
    x = [-2, 0, 1, 4, 12]
    y = [0, 3, 5, 14, 100]
    matrix = [[1, v] for v in x]
    multi = [[1, a, b] for a, b in [(-1, -1), (-1, 1), (1, -1), (1, 1), (0, 0), (2, 1)]]
    for name, rows, targets, weights, call in (
        ("plain", [[v] for v in x], y, [1]*5,
         f"reg.ols ({dense([[v] for v in x])}) ({dense(y)}) tol"),
        ("simple", matrix, y, [1]*5, f"reg.simple ({dense(x)}) ({dense(y)}) tol"),
        ("weighted", matrix, y, [1, 3, 2, 4, 0],
         f"reg.wls ({dense(matrix)}) ({dense(y)}) ({dense([1,3,2,4,0])}) tol"),
        ("multi", multi, [2, 5, 8, 7, -2, -1], [1]*6,
         f"reg.multiple ({dense(multi)}) ({dense([2,5,8,7,-2,-1])}) tol"),
        ("saturated", [[1, -1], [1, 2]], [0, 3], [1]*2,
         f"reg.simple ({dense([-1,2])}) ({dense([0,3])}) tol"),
        ("constant", matrix, [8]*5, [1]*5,
         f"reg.simple ({dense(x)}) ({dense([8]*5)}) tol"),
        ("strided", matrix, y, [1]*5,
         f"reg.ols (|: ({dense([list(column) for column in zip(*matrix, strict=True)])})) ({dense(y)}) tol"),
    ):
        source.append(f"{name} := unbox {call};")
        coeffs, fitted, residual, rank, rss, r2, df, se = weighted_fit(rows, targets, weights)
        for field, expected in (("coef", coeffs), ("fit", fitted), ("resid", residual)):
            cases.append(value_sequence(f".{field} {name}", expected, real=True,
                                        shape=[len(expected)], abs_tol=3e-12))
        for field, expected in (("rank", rank), ("df", df)):
            cases.append(numeric(f".{field} {name}", expected))
        cases.append(numeric(f".rss {name}", float(rss), real=True, abs_tol=3e-22))
        if r2 is None:
            cases.append(text(f".r2 {name}", "?0"))
        else:
            cases.append(numeric(f".r2 {name}", float(r2), real=True, optional=True,
                                 abs_tol=3e-13))
        if se is None:
            cases.append(text(f".se {name}", "?0"))
        else:
            cases.append(strip_tag(value_sequence(f".se {name}", se, real=True,
                                                   shape=[len(se)], abs_tol=3e-12), "?1 "))
    source.extend([
        "nearly := form [3n 2n] [1e-308r 0r 0r 1e308r 1e-308r 1e308r];",
        "ignored := unbox reg.wls nearly (form [3n] [1r 1r 4r]) (form [3n] [1r 1r 0r]) tol;",
    ])
    cases.extend([
        value_sequence(".fit ignored", [1, 1, 2], real=True, shape=[3]),
        value_sequence(".resid ignored", [0, 0, 2], real=True, shape=[3], abs_tol=3e-13),
        text(f"reg.ols ({dense([[1, 2], [2, 4], [3, 6]])}) ({dense([1,2,3])}) tol", "err rankdef"),
        text(f"reg.ols ({dense([[1], [2]])}) ({dense([1])}) tol", "err badshape"),
        text(f"reg.wls ({dense([[1], [2]])}) ({dense([1,2])}) ({dense([1,-1])}) tol", "err badparams"),
        text(f"reg.simple ({dense([1,2])}) ({dense([1,2])}) -1r", "err badparams"),
    ])
    return "\n".join(source), cases


def random_fixture():
    source = r"""
<< "rng";
<< "dist";
unbox(x) := ^= x { _ : ?! ?0; };
seed := unbox rng.seed 0n;
first := rng.real seed;
second := rng.real .2 first;
third := rng.real .2 second;
singleton := unbox rng.uint seed 1n;
permuted := .1 (unbox rng.perm seed 9n);
subset := .1 (unbox rng.indices seed 9n 4n 0b);
replaced := .1 (unbox rng.indices seed 2n 3n 1b);
labela := unbox rng.derive seed 2n;
labelb := unbox rng.derive seed 3n;
shuffle := .1 (unbox rng.shuffle seed ["north" "east" "south"]);
pick:rngstate->n->b->[z]->([z],rngstate)^staterr := &rng.pick;
"""
    # Published SplitMix64 first words from seed zero. This checks bit-grid
    # conversion and ordering independently of the Flux implementation.
    words = (0xe220a8397b1dcdaf, 0x6e789e6aa1b965f4, 0x06c45d188009454f)
    cases = [numeric(f".1 {name}", (word >> 11) / 2**53, real=True, rel_tol=0)
             for name, word in zip(("first", "second", "third"), words, strict=True)]
    cases.extend([
        numeric(".1 (rng.real seed)", (words[0] >> 11) / 2**53, real=True, rel_tol=0),
        numeric(".1 singleton", 1),
        numeric(".1 (rng.real .2 singleton)", (words[0] >> 11) / 2**53, real=True, rel_tol=0),
        numeric(".1 (unbox rng.uint seed 10n)", words[0] % 10 + 1),
        value_sequence("replaced", [(word & 1) + 1 for word in words]),
        text("== (>: &. permuted) [1n 2n 3n 4n 5n 6n 7n 8n 9n]", "1b"),
        text("# (=. subset)", "4"),
        text("== (>: &. shuffle) [\"east\" \"north\" \"south\"]", "1b"),
        text("== (.1 (rng.real labela)) (.1 (rng.real (unbox rng.derive seed 2n)))", "1b"),
        text("/= (.1 (rng.real labela)) (.1 (rng.real labelb))", "1b"),
        value_sequence(".1 (unbox (@@ pick (seed,3n,1b,[8z 13z])))",
                       [8 if word & 1 == 0 else 13 for word in words]),
        numeric(".1 (unbox rng.sample seed (unbox dist.bernoulli 0r))", 0., real=True),
        numeric(".1 (unbox rng.sample seed (unbox dist.bernoulli 1r))", 1., real=True),
        text("rng.seed 18446744073709551616n", "err range"),
        text("rng.uint seed 0n", "err badparams"),
        text("rng.indices seed 3n 4n 0b", "err badparams"),
    ])
    return source, cases


def inference_fixture():
    source = ['<< "infer";', '<< "rng";', 'unbox(x) := ^= x { _ : ?! ?0; };']
    cases = []
    t2 = lambda x: 0.5 + x / (2*math.sqrt(x*x+2))
    t4_u = lambda x: x / math.sqrt(x*x+4)
    t4 = lambda x: 0.5 + 0.75*t4_u(x) - 0.25*t4_u(x)**3
    half_width = math.sqrt(2/3) * .8 / math.sqrt(1-.8**2)
    source.append("ci := unbox infer.meanci [1r 2r 3r] 0.8r;")
    cases.extend(numeric(f".{i} ci", v, real=True) for i, v in enumerate(
        (2-half_width, 2+half_width), start=1))
    for name, call, statistic, df, cdf, direction in (
        ("one", "infer.ttest [1r 2r 3r] 1r 0z", math.sqrt(3), 2, t2, 0),
        ("lower", "infer.ttest [1r 2r 3r] 1r -1z", math.sqrt(3), 2, t2, -1),
        ("upper", "infer.ttest [1r 2r 3r] 1r 1z", math.sqrt(3), 2, t2, 1),
        ("paired", "infer.paired [2r 5r 6r] [1r 3r 3r] 0z", 2*math.sqrt(3), 2, t2, 0),
        ("unpaired", "infer.welch [1r 2r 3r] [2r 3r 4r] 1z", -math.sqrt(1.5), 4, t4, 1),
    ):
        source.append(f"{name} := unbox {call};")
        p = cdf(statistic) if direction == -1 else 1-cdf(statistic) if direction == 1 else 2*(1-cdf(abs(statistic)))
        cases.extend(numeric(f".{field} {name}", value, real=True, rel_tol=2e-10)
                     for field, value in (("stat", statistic), ("df", df), ("p", p)))

    statistic = 104/30 + 64/40
    source.append("gof := unbox infer.chisq [40r 28r 32r] [30r 30r 40r];")
    cases.extend(numeric(f".{field} gof", value, real=True)
                 for field, value in (("stat", statistic), ("df", 2), ("p", math.exp(-statistic/2))))

    xs = [2, 3, 7, 9]
    ys = [1, 5, 3, 9]
    rho = correlation(list(map(Fraction, xs)), list(map(Fraction, ys)))
    statistic = rho * math.sqrt(2/(1-rho*rho))
    source.append(f"peer := unbox infer.corr {seq(xs, r)} {seq(ys, r)} 0z;")
    cases.extend(numeric(f".{field} peer", value, real=True)
                 for field, value in (("stat", statistic), ("df", 2), ("p", 2*(1-t2(abs(statistic))))))

    source.extend([
        "state := unbox rng.seed 2651n;",
        "constant(xs:[r]):r := 9.25r;",
        "boot := unbox infer.bootstrap state 64n 0.95r &constant [1r 2r 3r 4r];",
    ])
    cases.extend([
        numeric(".1 (.1 boot)", 9.25, real=True),
        numeric(".2 (.1 boot)", 9.25, real=True),
    ])
    return "\n".join(source), cases


def probabilistic_boundaries():
    for expression, tag in [
        ("dist.normal 0r 0r", "badparams"),
        ("dist.binomial 9007199254740992n 0.5r", "badparams"),
        ("dist.duniform -9007199254740991z 9007199254740991z", "badparams"),
        ("dist.gamma -1r 1r", "badparams"),
        ("dist.poisson -1r", "badparams"),
        ("dist.geometric 0r", "badparams"),
        ("dist.mean (unbox dist.t 1r)", "undefined"),
        ("dist.var (unbox dist.t 2r)", "undefined"),
        ("dist.pdf (unbox dist.beta 0.5r 2r) 0r", "undefined"),
        ("dist.var (unbox dist.normal 0r 1e250r)", "range"),
        ("dist.quantile (unbox dist.normal 0r 1r) 0r", "range"),
        ("dist.quantile (unbox dist.exponential 1r) 1r", "range"),
        ("dist.quantile (unbox dist.bernoulli 0.5r) -0.01r", "badparams"),
    ]:
        yield text(expression, "err " + tag)
    for expression, value in [
        ("dist.quantile (unbox dist.beta 1r 2r) 1r", 1),
        ("dist.quantile (unbox dist.geometric 1r) 1r", 1),
        ("dist.quantile (unbox dist.poisson 0r) 1r", 0),
        ("dist.pdf (unbox dist.poisson 0r) 0r", 1),
        ("dist.pdf (unbox dist.binomial 4n 1r) 4r", 1),
    ]:
        yield numeric(expression, value, result=True, real=True)


def fatal_cases(binary, source):
    statistic = '<< "stat";'
    rng = '<< "rng"; unbox(x) := ^= x { _ : ?! ?0; }; s := unbox rng.seed 0n;'
    boot = (rng + '\n<< "infer";\n'
            'fail(xs:[r]):r := / 1r 0r;')
    beta = ('<< "dist"; unbox(x) := ^= x { _ : ?! ?0; }; '
            'd := unbox dist.beta 10000r 10001r;')
    cases = (
        (statistic, "stat.rollvar 0n [1q 2q]", "window", {}),
        (statistic, "stat.quantile 1.1q [1q 2q]", "probability", {}),
        (statistic, "stat.wmean [1q -1q] [1q 2q]", "nonnegative", {}),
        (statistic, "stat.cov [1q] [1q 2q]", "equal lengths", {}),
        (statistic, "stat.var (form [2n 2n] [1q 2q 3q 4q])", "rank-one", {}),
        (statistic, "stat.histogram 32n [1q 2q]", "collection", {"FLUX_MAX_ELEMENTS": "16"}),
        (rng, "rng.perm s 32n", "collection", {"FLUX_MAX_ELEMENTS": "16"}),
        (rng, "rng.bootstrap s 2n 4n 16n", "collection", {"FLUX_MAX_ELEMENTS": "32"}),
        (boot, "infer.bootstrap s 60n 0.95r &fail [1r 2r 3r 4r]",
         "execution limit", {"FLUX_MAX_WORK": "100"}),
        (boot, "infer.bootstrap s 30n 0.95r &fail [1r 2r 3r 4r]",
         "iteration", {"FLUX_MAX_NUMERIC_ITERATIONS": "5"}),
        (beta, "dist.cdf d 0.499r", "iteration", {"FLUX_MAX_NUMERIC_ITERATIONS": "4"}),
        (beta, "dist.cdf d 0.499r", "execution limit", {"FLUX_MAX_WORK": "60"}),
    )
    for header, expression, marker, overrides in cases:
        source.write_text(f"{header}\n!^{{ ! print ({expression}); }};\n", encoding="ascii")
        failures = [cli(binary, source, mode, overrides) for mode in (0, 1)]
        for output in failures:
            first = output.stderr.splitlines()[0] if output.stderr else ""
            if not output.returncode or output.stdout or ": R0001:" not in first or marker not in first:
                raise ValueError(f"{expression}: expected fatal runtime {marker!r}, got {output}")
        if (failures[0].returncode, failures[0].stderr) != (failures[1].returncode, failures[1].stderr):
            raise ValueError(f"{expression}: optimization changed the failure outcome")
    return len(cases)


def module_fixture(binary, source):
    (source.parent / "model.flx").write_text(
        '<< "dist";\n>> (model, t);\n'
        'model(mu:r):distribution^staterr := dist.normal mu 1r;\n'
        't:distribution->r->r^staterr := &dist.sf;\n', encoding="ascii",
    )
    header = """<< "dist" : probability;
<< "./model.flx" : m;
unbox(x) := ^= x { _ : ?! ?0; };
apperr :: { | refused; };
model := unbox m.model 3r;
twotail(d:distribution):r^apperr := ^{
    ^= probability.sf d 3r { _ : ^: refused; }
};
"""
    count = verify(binary, source, header, [
        numeric("probability.mean model", 3., result=True, real=True),
        numeric("twotail model", 0.5, result=True, real=True),
        numeric("@@ m.t (model,3r)", 0.5, result=True, real=True),
        numeric("@ (\\x -> @ (@ &probability.pdf model) x) 3r", 1/math.sqrt(2*math.pi),
                result=True, real=True),
    ])
    source.write_text(header + "bad(d:distribution):r^apperr := ^{ ^? probability.sf d 0r };\n!^{};\n",
                      encoding="ascii")
    for mode in (0, 1):
        output = cli(binary, source, mode)
        if not output.returncode or "E0402:" not in output.stderr or output.stdout:
            raise ValueError(f"incompatible staterr propagation was not rejected: {output}")
    return count + 1


def cli(binary, source, mode, overrides=None):
    path = source.resolve(strict=True)
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith("FLUX_")}
    env["FLUX_OPTIMIZE"] = str(mode)
    env.update(overrides or {})
    return subprocess.run(
        [binary, "run-hir", path], env=env, capture_output=True, text=True,
        cwd=path.parent, timeout=30, check=False,
    )


def verify(binary, source, declarations, cases, batch_size=48):
    observed = 0
    failures = []
    for start in range(0, len(cases), batch_size):
        batch = cases[start:start + batch_size]
        code = declarations + "\n!^{\n" + "".join(
            f"    ! print ({case.expression});\n" for case in batch) + "};\n"
        source.write_text(code, encoding="ascii")
        outputs = [cli(binary, source, mode) for mode in (0, 1)]
        for mode, process in enumerate(outputs):
            if process.returncode != 0 or process.stderr:
                raise RuntimeError(f"batch {start}, optimize={mode}: {process.stderr}\n{code}")
        if outputs[0].stdout != outputs[1].stdout:
            generic = outputs[0].stdout.splitlines()
            optimized = outputs[1].stdout.splitlines()
            if len(generic) != len(optimized):
                failures.append(f"batch {start}: generic/optimized output length differs")
            for case, actual, fast in zip(batch, generic, optimized):
                if actual != fast:
                    failures.append(
                        f"{case.expression}: generic {actual!r} != optimized {fast!r}")
        lines = outputs[0].stdout.splitlines()
        if len(lines) != len(batch):
            raise RuntimeError(
                f"batch {start}: expected {len(batch)} outputs, got {len(lines)}\n{code}")
        for case, actual in zip(batch, lines, strict=True):
            if not case.matches(actual):
                failures.append(f"{case.expression}: expected {case.expected}, got {actual!r}")
            observed += 1
    if failures:
        raise ValueError("\n".join(failures))
    return observed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--rounds", type=int, default=16)
    parser.add_argument("--baseline", action="store_true", help="exercise only the legacy prelude")
    parser.add_argument("--seed", type=int, default=0xF024)
    args = parser.parse_args()
    if not 1 <= args.rounds <= 128:
        parser.error("--rounds must be 1-128")
    binary = args.binary.resolve(strict=True)
    rng = Random(args.seed)
    baseline = [case for _ in range(args.rounds) for case in existing_cases(rng)]
    with TemporaryDirectory(prefix="flux-statistica-") as directory:
        source = Path(directory) / "oracle.flx"
        count = verify(binary, source, "", baseline)
        if not args.baseline:
            stats_cases = [*statistic_boundaries(), *additional_statistics()]
            for _ in range(args.rounds):
                stats_cases.extend(statistic_cases(rng))
            count += verify(binary, source,
                            '<< "stat";\n<< "arr";\nempty:[q] := [];\n'
                            'table := #: .{value := [1q 7q]; station := ["east" "west"];};\n'
                            'centered:[r]->?r := &{ stat.mean };\n'
                            'densepart := arr.sect [2n] [3n] (form [5n] [40q 1q 4q 7q 50q]);\n'
                            'densemean:array[q]->?q := &stat.mean;',
                            stats_cases)
            count += verify(binary, source,
                            '<< "dist";\nunbox(x) := ^= x { _ : ?! ?0; };',
                            [*probability_cases(), *probabilistic_boundaries(), *atom_quantiles()])
            declarations, cases = regression_fixture()
            count += verify(binary, source, declarations, cases)
            declarations, cases = inference_fixture()
            count += verify(binary, source, declarations, cases)
            declarations, cases = random_fixture()
            count += verify(binary, source, declarations, cases)
            count += fatal_cases(binary, source)
            count += module_fixture(binary, source)
    print(f"{count} independent Statistica results matched in each optimization mode")


if __name__ == "__main__":
    main()
