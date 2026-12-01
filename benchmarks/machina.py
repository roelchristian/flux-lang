#!/usr/bin/env python3
"""Paired Flux end-to-end benchmarks with checked results and optional Linux peak RSS.

Use locked release binaries that accept the same canonical fixtures and
support the selected workloads. Use the benchmark scripts at revision
00d2805 to replay comparisons involving historical syntax.

Small smoke run:
  python3 benchmarks/machina.py BASELINE CANDIDATE --groups shared dense matrix --elements 32 --matrix-sizes 4 --runs 3

Compare construction and in-process phases:
  python3 benchmarks/machina.py BASELINE CANDIDATE --generic --phases --groups construction dense edge --elements 10000 100000 --runs 5

Compare checked DAG workloads on both implementations and policies:
  python3 benchmarks/machina.py BASELINE CANDIDATE --compare-generic --machina-metrics --inspect-plans --groups dag --elements 1000 100000 --env FLUX_MAX_WORK=4000000 --runs 5

Wall time includes startup, checking, preparation and checked output.
Phase eval time includes preparation and output; it is not kernel-only.
Matched setup controls and trials at different --kernel-repeats help
distinguish those costs. Large vectors and 128–1024 square products are
opt-in. Use explicit per-arm FLUX_MAX_ELEMENTS, FLUX_MAX_WORK and
FLUX_MAX_MEMORY overrides for 10M; inherited FLUX_* settings are removed.
"""
import argparse
import csv
from fractions import Fraction
import json
import math
from pathlib import Path
import platform
import re
import sys
from tempfile import TemporaryDirectory

from common import arithmetic_declarations, dims as dimensions, vector as sequence
from paired import Arm, WARMUPS, Workload, arm_records, emit, result, rss_tool, run_workload, script


DEFAULT_GROUPS = ("shared", "dense", "mathesis", "matrix")
GROUPS = (*DEFAULT_GROUPS, "construction", "edge", "dag", "rectangular", "functional")
MATRIX_SIZES = (128, 256, 512, 1024)
LARGE_SIZES = (100_000, 1_000_000, 10_000_000)
INT_LIMIT = 10_000_000


def sampled(length):
    return tuple(dict.fromkeys((1, (length + 1) // 2, length)))


def cell(name, *indices):
    return f"(?! (.: {dimensions(*indices)} {name}))"


def numeric_sample(name, coords):
    return [cell(name, *indices) for indices in coords]


def real_literal(value):
    return repr(float(value)) + "r"


def approximate_sample(name, coords, want):
    return [
        f"(< (| (- {cell(name, *point)} {real_literal(expected)})) 1e-12r)"
        for point, expected in zip(coords, want)
    ]


def shared_workloads(args, directory):
    n = args.scalar_elements
    yield Workload(
        f"squares-pipeline-{n}",
        "shared",
        script("", f"(| =>\n        .. 1z {n}z\n        ** $ 2n\n        +/ $\n    )"),
        f"{n * (n + 1) * (2 * n + 1) // 6}\n",
        metadata={"elements": n},
    )
    decls = args.declarations
    yield Workload(
        f"scalar-check-{decls}",
        "shared",
        arithmetic_declarations(decls, "z"),
        "",
        mode="check",
        metadata={"declarations": decls},
    )
    n, groups = args.csv_rows, min(args.csv_rows, 32)
    with (directory / "observations.csv").open("w", encoding="ascii", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(("value", "bucket"))
        writer.writerows((i, f"k{i % groups}") for i in range(n))
    yield Workload(
        f"csv-aggregate-{n}",
        "shared",
        f'''<< "csv"
<< "df"
obs ::
    bucket:s
    value:z
summ(k:s,t:#obs) := .{{ bucket := k, total := +/ .value t }}
none:[obs] := []
!^ =>
    t:#obs := ^= ! csv.read "observations.csv" =>
        _ : #: none
    g := df.agg &.bucket &summ t
    ! print (# g, +/ .total g)
''',
        result(groups, n * (n - 1) // 2) + "\n",
        metadata={"rows": n, "groups": groups},
    )


def real_vector(n):
    return f"a := / (:r (form {dimensions(n)} (.. 1z {n}z))) {n}r"


def real_output(name, group, definitions, steps, points, values, n, repeat=1):
    return emit(
        name, group, definitions, steps,
        ["dim value", *approximate_sample("value", points, values)],
        [sequence([n]), *("1b" for _ in points)],
        repeat=repeat, elements=n, input_payload_f64_bytes=8 * n,
    )


def sampled_array(name, group, definitions, steps, shape, points, values, *, variable="value", **metadata):
    return emit(
        name, group, definitions, steps,
        [f"dim {variable}", *numeric_sample(variable, points)],
        [sequence(shape), *values], **metadata,
    )


def dense_workloads(args, n):
    shape = (n,)
    items = f"form {dimensions(n)} (.. 1z {n}z)"
    points = [(i,) for i in sampled(n)]
    expected = [i for i, in points]
    triples = [i * 3 + 2 for i in expected]
    total = n * (n + 1) // 2
    real = f"a := :r ({items})"
    real_metadata = {"elements": n, "input_payload_f64_bytes": 8 * n}
    # Integer-valued real inputs keep each prefix sum exactly representable
    # even at 10M cells, so both domains share independent integer witnesses.
    for kind, suffix, definitions, metadata in (
        ("dense", "z", f"a := {items}", {"elements": n}),
        ("real", "r", real, real_metadata),
    ):
        yield sampled_array(
            f"{kind}-input-{n}", "dense", definitions, "", shape, points, expected,
            variable="a", **metadata,
        )
        yield sampled_array(
            f"{kind}-arithmetic-{n}", "dense", definitions, f"value := + (* a 3{suffix}) 2{suffix}",
            shape, points, triples, repeat=args.kernel_repeats, **metadata,
        )
        yield sampled_array(
            f"{kind}-sum-{n}", "dense", definitions, "value := +/ a", (), [()], [total],
            repeat=args.kernel_repeats, **metadata,
        )
    yield real_output(
        f"real-negation-chain-{n}", "dense", real,
        "value := -: -: -: -: -: a", points, [-i for i in expected], n,
        args.kernel_repeats,
    )
    yield sampled_array(
        f"real-comparison-{n}", "dense", real, f"value := >= a {real_literal(n / 2)}",
        shape, points, ("1b" if 2 * i >= n else "0b" for i in expected),
        repeat=args.kernel_repeats, **real_metadata,
    )
    rows, cols = rectangular_shape(n, args.width)
    definitions = f"a := form {dimensions(rows, cols)} (.. 1z {n}z)"
    points = tuple(dict.fromkeys((*zip(sampled(rows), sampled(cols)), (1, cols), (rows, 1))))
    yield sampled_array(
        f"dense-broadcast-{rows}x{cols}", "dense",
        definitions + f"\nb := form {dimensions(cols)} (.. 101z {100 + cols}z)",
        "value := + a b", (rows, cols), points,
        ((r - 1) * cols + 2 * c + 100 for r, c in points),
        repeat=args.kernel_repeats, elements=n,
    )
    # Reverse both axes, then take a nonzero-offset rectangular view.
    starts = (2 if cols > 1 else 1, 2 if rows > 1 else 1)
    c_count, r_count = cols - starts[0] + 1, rows - starts[1] + 1
    points = list(dict.fromkeys(((1, 1), (c_count, 1), (1, r_count), (c_count, r_count))))
    yield sampled_array(
        f"dense-transpose-section-{rows}x{cols}", "dense", '<< "arr"\n' + definitions,
        f"value := arr.sect {dimensions(*starts)} {dimensions(c_count, r_count)} (|: a)",
        (c_count, r_count), points, ((r + starts[1] - 2) * cols + c + starts[0] - 1 for c, r in points),
        repeat=args.kernel_repeats, elements=n,
    )


def rectangular_shape(n, width):
    cols = next(c for c in range(min(n, width), 0, -1) if n % c == 0)
    return n // cols, cols


def construction_workloads(args, n):
    """Control input paths without hiding escaping sequences or strided copies."""
    points = sampled(n)
    coords = [(i,) for i in points]
    items = f".. 1z {n}z"
    shape = dimensions(n)
    yield emit(
        f"construction-range-{n}", "construction", f"a := {items}", "",
        ["# a", *(f"(?! (.: {i}n a))" for i in points)],
        [n, *points], elements=n, path="ordinary range",
    )
    # The sequence remains independently observable after it is used by form.
    yield emit(
        f"construction-escaped-form-{n}", "construction",
        f"items := {items}\na := form {shape} items", "",
        ["dim a", "# items", *numeric_sample("a", coords)],
        [sequence([n]), n, *points], elements=n, path="escaped sequence",
    )
    for domain in ("z", "n", "r"):
        init = (f":r (form {shape} ({items}))" if domain == "r"
                else f"form {shape} (.. 1{domain} {n}{domain})")
        yield sampled_array(
            f"construction-inline-{domain}-{n}", "construction", f"a := {init}", "",
            (n,), coords, points, variable="a", elements=n, path=f"inline {domain}",
        )
    # This control matches the input preparation of the Mathesis workloads.
    yield real_output(
        f"construction-normalized-real-{n}", "construction",
        '<< "math"\n' + real_vector(n), "value := a",
        coords, [i / n for i in points], n,
    )

    rows, cols = rectangular_shape(n, args.width)
    base = f"a := :r (form {dimensions(rows, cols)} ({items}))"
    for layout, source in (("contiguous", "a"), ("strided", "(|: a)")):
        wanted = points if layout == "contiguous" else tuple(
            ((i - 1) % rows) * cols + (i - 1) // rows + 1 for i in points
        )
        yield sampled_array(
            f"construction-reshape-{layout}-{n}", "construction", base,
            f"value := form {shape} {source}", (n,), coords, wanted,
            repeat=args.kernel_repeats, elements=n, path=f"{layout} reshape",
        )

    # Combine a strided input with a singleton-axis broadcast.
    view_points = list(dict.fromkeys(((1, 1), (cols, rows), ((cols + 1) // 2, (rows + 1) // 2))))
    values = [((j - 1) * cols + i) + j for i, j in view_points]
    yield sampled_array(
        f"real-strided-broadcast-{n}", "construction",
        base + f"\nb := |: a\noffsets := :r (form {dimensions(rows)} (.. 1z {rows}z))",
        "value := + b offsets", (cols, rows), view_points, values,
        repeat=args.kernel_repeats, elements=n,
    )


def edge_workloads(args, n):
    # Every element grows past compact i64; never measure wrapping as success.
    end = (1 << 63) - 1
    points = sampled(n)
    yield emit(
        f"exact-widening-{n}", "edge",
        f"a := form {dimensions(n)} (.. {end - n + 1}z {end}z)",
        f"value := + a {n}z",
        ["dim value", *numeric_sample("value", [(i,) for i in points])],
        [sequence([n]), *(end + i for i in points)], repeat=args.kernel_repeats,
        elements=n,
    )
    # Keep arbitrary precision separate from large compact throughput.
    count = min(n, 2048)
    big = 1 << 128
    points = sampled(count)
    yield emit(
        f"arbitrary-exact-{count}-at-{n}", "edge",
        f"a := form {dimensions(count)} (.. {big + 1}z {big + count}z)",
        "value := + a 3z",
        ["dim value", *numeric_sample("value", [(i,) for i in points])],
        [sequence([count]), *(big + i + 3 for i in points)],
        repeat=args.kernel_repeats, elements=count,
    )
    columns = max(n // 2, 1)
    definitions = (
        f"positive := :r (form {dimensions(columns)} (.. 1z {columns}z))\n"
        "pattern := form [2n 1n] [-0.0r 0.0r]\na := * pattern positive"
    )
    checks = [(1, 1), (2, columns)]
    for parity, chain, values in (
        ("even", "-: -: -: -: a", ("-0", "0")),
        ("odd", "-: -: -: -: -: a", ("0", "-0")),
    ):
        yield sampled_array(
            f"signed-zero-{parity}-{n}", "edge", definitions, f"value := {chain}",
            (2, columns), checks, values, repeat=args.kernel_repeats, elements=2 * columns,
        )


def mathesis_workloads(args, n):
    points = [(i,) for i in sampled(n)]
    definitions = '<< "math"\n' + real_vector(n)
    for function in ("sin", "exp"):
        values = [getattr(math, function)(i / n) for i, in points]
        yield real_output(
            f"dense-{function}-{n}", "mathesis", definitions,
            f"value := math.{function} a", points, values, n, args.kernel_repeats,
        )


def matrix_workloads(args, n):
    # A is row-major 1..n², B is A's transpose. Every coefficient/product
    # and partial sum is exactly representable in binary64 for n <= 1024.
    # Samples have a closed-form dot product, independent of Flux kernels.
    definitions = (
        '<< "arr"\n'
        f"a := :r (form {dimensions(n, n)} (.. 1z {n * n}z))\n"
    )
    points = list(dict.fromkeys(((1, 1), (1, n), ((n + 1) // 2, (n + 1) // 2), (n, n))))
    sum_k = n * (n + 1) // 2
    sum_k2 = n * (n + 1) * (2 * n + 1) // 6
    want = [
        n ** 3 * (i - 1) * (j - 1) + n * (i + j - 2) * sum_k + sum_k2
        for i, j in points
    ]
    for layout, binding in (
        ("strided", "b := |: a"),
        ("contiguous", f"b := form {dimensions(n, n)} (,. (|: a))"),
    ):
        setup = definitions + binding
        metadata = {"elements": n * n, "right_layout": layout,
                    "input_payload_f64_bytes": 8 * n * n}
        yield sampled_array(
            f"matrix-input-{layout}-{n}x{n}", "matrix", setup, "", (n, n), points,
            ((j - 1) * n + i for i, j in points), variable="b", **metadata,
        )
        yield sampled_array(
            f"matmul-{layout}-{n}x{n}", "matrix", setup, "value := arr.mul a b", (n, n), points, want,
            repeat=args.kernel_repeats, multiply_accumulates=n ** 3, **metadata,
        )


def dag_workloads(args, n):
    """Same-shape and broadcast DAGs; closed-form exact output checks."""
    shapes = dimensions(n)
    definition = (
        f"a := :r (form {shapes} (.. 1z {n}z))\n"
        f"b := :r (form {shapes} (.. -{n}z -1z))"
    )
    boundary = (n + 1) // 3
    limit = (3 * n + 3) // 4
    points = sorted({*sampled(n), *(i for i in (boundary, boundary + 1, limit - 1, limit) if 1 <= i <= n)})
    coords = [(i,) for i in points]
    yield emit(
        f"dag-two-input-setup-{n}", "dag", definition, "",
        ["dim a", *numeric_sample("a", coords), *numeric_sample("b", coords)],
        [sequence([n]), *points, *(i - n - 1 for i in points)],
        elements=n, role="setup",
    )
    for name, step, truth in (
        ("compare", "<= (| (-: a)) (* (| b) 0.5r)", lambda i: 3 * i <= n + 1),
        ("mixed", f"|| (&& (<= (| (-: a)) (* (| b) 0.5r)) 1b) (~ (< (:r a) {limit}r))",
         lambda i: 3 * i <= n + 1 or i >= limit),
        # Unlike the proven total stages, unrestricted real + is a partial
        # operation even when this particular fixture cannot overflow.
        ("partial-control", "+ (| (-: a)) (* (| b) 0.5r)", None),
    ):
        items = (
            ["1b" if truth(i) else "0b" for i in points] if truth
            else [str(Fraction(2 * i + n + 1 - i, 2)) for i in points]
        )
        values = (
            numeric_sample("value", coords) if truth
            else [f"(:q {cell('value', i)})" for i in points]
        )
        yield emit(
            f"dag-two-input-{name}-{n}", "dag", definition, f"value := {step}",
            ["dim value", *values], [sequence([n]), *items],
            repeat=args.kernel_repeats, elements=n,
            role="partial control" if truth is None else "kernel",
            throughput_units=n * args.kernel_repeats,
        )

    rows, cols = rectangular_shape(n, args.width)
    base = (
        '<< "arr"\n'
        f"a := :r (form {dimensions(rows, cols)} (.. 1z {n}z))"
    )
    for layout, setup, operand, count, expected in (
        (
            "contiguous", base, "a", rows,
            lambda i: -Fraction(cols * cols * (i - 1) + cols * (cols + 1) // 2, 2),
        ),
        (
            "strided", base + "\nview := |: a", "view", cols,
            lambda j: -Fraction(rows * j + cols * rows * (rows - 1) // 2, 2),
        ),
    ):
        points = sampled(count)
        yield emit(
            f"dag-final-axis-{layout}-{n}", "dag", setup,
            f"value := +/ (-: (| (* {operand} 0.5r)))",
            ["dim value", *(f"(:q {cell('value', i)})" for i in points)],
            [sequence([count]), *(str(expected(i)) for i in points)],
            repeat=args.kernel_repeats, elements=n, layout=layout, role="kernel",
            throughput_units=n * args.kernel_repeats,
        )

    if min(rows, cols) < 2:
        return
    # After the transpose and section, view[c,r] == r * cols + c + 1
    # (one-based logical coordinates). The RHS varies along the trailing axis.
    boundary = 2 * rows // 3
    row_samples = {1, max(1, boundary - 1), min(rows - 1, boundary + 1), rows - 1}
    places = sorted((c, r) for c in {1, cols - 1} for r in row_samples)
    shape = (cols - 1, rows - 1)
    setup = (
        base
        + f"\nview := arr.sect [2n 2n] {dimensions(*shape)} (|: a)"
        + f"\nb := * (:r (form {dimensions(rows - 1)} (.. -{rows - 1}z -1z))) {4 * cols}r"
        + "\nbias := * (| b) 0.5r"
    )
    yield emit(
        f"dag-strided-broadcast-setup-{n}", "dag", setup, "",
        ["dim view", *numeric_sample("view", places), cell("b", 1)],
        [sequence(shape), *(r * cols + c + 1 for c, r in places), -4 * cols * (rows - 1)],
        elements=n, output_elements=(cols - 1) * (rows - 1), role="setup",
    )
    expected = ["1b" if 2 * (r * cols + c + 1) <= 4 * cols * (rows - r) else "0b"
                for c, r in places]
    for name, rhs, role in (
        ("strided-broadcast", "bias", "kernel"),
        ("computed-broadcast-control", "(* (| b) 0.5r)", "layout barrier"),
    ):
        # Do not silently label a rejected smaller computed branch as fused.
        # The planner can broadcast the already evaluated packed bias leaf.
        yield sampled_array(
            f"dag-{name}-{n}", "dag", setup, f"value := <= (| (-: view)) {rhs}",
            shape, places, expected,
            repeat=args.kernel_repeats, elements=n,
            output_elements=(cols - 1) * (rows - 1), role=role,
            throughput_units=(cols - 1) * (rows - 1) * args.kernel_repeats,
        )


def rectangular_matrix_workloads(args, n):
    """Rectangular, odd-sized contractions exercise any final partial tile."""
    rows, inner, cols = n + 1, max(1, n - 3), max(1, n - 1)
    definition = (
        '<< "arr"\n'
        f"i := form {dimensions(rows, 1)} (.. 1z {rows}z)\n"
        f"k := form {dimensions(1, inner)} (.. 1z {inner}z)\n"
        f"j := form {dimensions(cols, 1)} (.. 1z {cols}z)\n"
        "a := :r (+ i k)\nb_view := |: (:r (- k j))"
    )
    ones = inner * (inner + 1) // 2
    squares = inner * (inner + 1) * (2 * inner + 1) // 6
    points = sorted({(1, 1), (1, cols), (rows // 2 + 1, cols // 2 + 1), (rows, 1), (rows, cols)})
    for layout, binding in (
        ("strided", "b := b_view"),
        ("contiguous", f"b := form {dimensions(inner, cols)} (,. b_view)"),
    ):
        setup = definition + "\n" + binding
        suffix = f"{layout}-{rows}x{inner}x{cols}"
        macs = rows * inner * cols
        yield emit(
            f"rect-matmul-setup-{suffix}", "rectangular", setup, "",
            ["dim a", "dim b", cell("a", rows, inner), cell("b", inner, cols)],
            [sequence([rows, inner]), sequence([inner, cols]), rows + inner, inner - cols],
            role="setup", layout=layout,
        )
        yield sampled_array(
            f"rect-matmul-{suffix}", "rectangular", setup, "value := arr.mul a b",
            (rows, cols), points, (squares + (i - j) * ones - i * j * inner for i, j in points),
            repeat=args.kernel_repeats, role="kernel", layout=layout,
            multiply_accumulates=macs, throughput_units=macs * args.kernel_repeats,
        )


def functional_workloads(args, n):
    """Typed callbacks, ordered contraction, and an unproven partial control."""
    setup = (
        '<< "math"\n'
        f"a := :r (form {dimensions(n)} (.. 1z {n}z))"
    )
    places = sampled(n)
    coords = [(i,) for i in places]
    for label, expr, definitions, values in (
        ("map-map", "@: &-: (@: &math.cos a)", setup,
         (-math.cos(i) for i in places)),
        ("map-user", "@: &magnitude a", setup + "\nmagnitude(x:~a):~a | num ~a := | x",
         iter(places)),
        ("partial-control", "@: &math.exp (@: &math.sin scaled)",
         setup + f"\nscaled := / a {n}r",
         (math.exp(math.sin(i / n)) for i in places)),
    ):
        yield real_output(
            f"functional-{label}-{n}", "functional", definitions,
            f"value := {expr}", coords, values, n, args.kernel_repeats,
        )
    rows, cols = rectangular_shape(n, args.width)
    base = f"a := :r (form {dimensions(rows, cols)} (.. 1z {n}z))"
    for layout, definitions, operand, count, model in (
        ("contiguous", base, "a", rows,
         lambda i: -(cols * cols * (i - 1) + cols * (cols + 1) // 2)),
        ("strided", base + "\nview := |: a", "view", cols,
         lambda j: -(rows * j + cols * rows * (rows - 1) // 2)),
    ):
        points = sampled(count)
        yield emit(
            f"functional-map-reduce-{layout}-{n}", "functional", definitions,
            f"value := +/ (@: &-: {operand})",
            ["dim value", *(f"(:z {cell('value', i)})" for i in points)],
            [sequence([count]), *(model(i) for i in points)],
            repeat=args.kernel_repeats, elements=n, layout=layout, role="kernel",
            throughput_units=n * args.kernel_repeats,
        )


def workloads(args, directory):
    if "shared" in args.groups:
        yield from shared_workloads(args, directory)
    vector_groups = (
        ("dense", dense_workloads), ("mathesis", mathesis_workloads),
        ("construction", construction_workloads), ("edge", edge_workloads), ("dag", dag_workloads),
        ("functional", functional_workloads),
    )
    matrix_groups = (("matrix", matrix_workloads), ("rectangular", rectangular_matrix_workloads))
    sizes = (*args.elements, *(LARGE_SIZES if args.large else ()))
    matrices = MATRIX_SIZES if args.standard_matrices else args.matrix_sizes
    for counts, groups in ((sizes, vector_groups), (matrices, matrix_groups)):
        selected = [build for name, build in groups if name in args.groups]
        for n in dict.fromkeys(counts):
            for build in selected:
                yield from build(args, n)


def env_pairs(items):
    pairs = {}
    for pair in items:
        key, sep, value = pair.partition("=")
        if not sep or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", key) or "\0" in value:
            raise ValueError(f"invalid KEY=VALUE override: {pair!r}")
        pairs[key] = value
    return pairs


def arm(name, path, flags, env):
    overrides = env_pairs(env)
    # Explicit options and CLI prefixes may choose another policy.
    if not flags:
        overrides.setdefault("FLUX_OPTIMIZE", "1")
    return Arm(name, path.resolve(strict=True), tuple(flags), overrides)


def bound(value, lo, hi, label):
    if not lo <= value <= hi:
        raise ValueError(f"{label} must be between {lo} and {hi}")
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path, help="baseline release binary supporting the selected canonical workloads")
    parser.add_argument("after", type=Path, help="candidate release binary")
    parser.add_argument("--reference", type=Path, help="optional third release binary supporting the selected canonical workloads")
    parser.add_argument("--generic", action="store_true",
                        help="also test the candidate with FLUX_OPTIMIZE=0 (or an explicit runtime flag)")
    parser.add_argument("--compare-generic", action="store_true",
                        help="also test both binaries with FLUX_OPTIMIZE=0")
    parser.add_argument("--env", action="append", default=[], metavar="KEY=VALUE",
                        help="set the same override on every arm before arm-specific overrides")
    for prefix in ("before", "after", "reference", "generic"):
        parser.add_argument(f"--{prefix}-arg", action="append", default=[],
                            help="repeatable CLI prefix argument; use = for flags")
        parser.add_argument(f"--{prefix}-env", action="append", default=[], metavar="KEY=VALUE",
                            help="repeatable subprocess environment override")
    parser.add_argument("--groups", nargs="+", choices=GROUPS, default=list(DEFAULT_GROUPS))
    parser.add_argument("--match", action="append", default=[], metavar="REGEX",
                        help="only workload names matching at least one pattern")
    parser.add_argument("--elements", nargs="+", type=int, default=[10_000],
                        help="dense/vector element counts, at most 100,000 without --large")
    parser.add_argument("--large", action="store_true",
                        help="opt in to additionally testing 100,000, 1M and 10M elements")
    parser.add_argument("--matrix-sizes", nargs="+", type=int, default=[16, 32])
    parser.add_argument("--standard-matrices", action="store_true",
                        help="use 128, 256, 512, 1024 instead of --matrix-sizes")
    parser.add_argument("--scalar-elements", type=int, default=10_000)
    parser.add_argument("--declarations", type=int, default=4_000)
    parser.add_argument("--csv-rows", type=int, default=6_000)
    parser.add_argument("--width", type=int, default=64, help="trailing axis of rectangular workloads")
    parser.add_argument("--kernel-repeats", type=int, default=1,
                        help="repeat each kernel on shared inputs within each timed script")
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--timeout", type=float, default=120.0, help="seconds per subprocess")
    parser.add_argument("--phases", action="store_true",
                        help="also collect paired CLI phase timings on verified arms")
    parser.add_argument("--machina-metrics", action="store_true",
                        help="collect optional planner/work/ledger counters during phase runs")
    parser.add_argument("--inspect-plans", action="store_true",
                        help="record the candidate's untimed static `flux plan` report")
    parser.add_argument("--no-rss", action="store_true", help="disable peak RSS sampling")
    parser.add_argument("--allow-limits", action="store_true",
                        help="report checked budget diagnostics as unmeasured limits, not successes")
    parser.add_argument("--allow-timeouts", action="store_true",
                        help="report timeouts as unmeasured arms instead of aborting")
    args = parser.parse_args()
    args.phases |= args.machina_metrics
    try:
        if args.runs < 3 or not math.isfinite(args.timeout) or args.timeout <= 0:
            raise ValueError("runs must be at least 3; timeout must be positive and finite")
        for n in args.elements:
            bound(n, 1, INT_LIMIT if args.large else 100_000, "elements")
        for n in args.matrix_sizes:
            bound(n, 1, 1024, "matrix size")
        for n in (args.scalar_elements, args.declarations, args.csv_rows, args.width):
            bound(n, 1, 100_000, "shared/width size")
        bound(args.kernel_repeats, 1, 64, "kernel repeats")
        before = arm("before", args.before, args.before_arg, args.env + args.before_env)
        after = arm("after", args.after, args.after_arg, args.env + args.after_env)
        arms = [before, after]
        if args.reference:
            arms.insert(0, arm("reference", args.reference, args.reference_arg,
                               args.env + args.reference_env))
        if args.compare_generic:
            arms.append(Arm("before-generic", before.binary, before.flags,
                            {**before.env, "FLUX_OPTIMIZE": "0"}))
        if args.generic or args.compare_generic:
            overrides = {k: v for k, v in after.env.items() if k != "FLUX_OPTIMIZE"}
            generic = env_pairs(args.generic_env)
            if generic.get("FLUX_OPTIMIZE", "0") != "0":
                raise ValueError("--generic requires FLUX_OPTIMIZE=0")
            if not args.generic_arg:
                generic.setdefault("FLUX_OPTIMIZE", "0")
            arms.append(Arm("after-generic", after.binary, after.flags + tuple(args.generic_arg),
                            {**overrides, **generic}))
        matches = tuple(map(re.compile, args.match))
    except (OSError, ValueError, re.error) as exc:
        parser.error(str(exc))
    timer = rss_tool(args.no_rss)
    with TemporaryDirectory(prefix="flux-machina-") as temp:
        directory = Path(temp)
        source = directory / "machina.flx"
        results = {
            w.name: run_workload(w, arms, directory, source, timer, args)
            for w in workloads(args, directory)
            if not matches or any(regex.search(w.name) for regex in matches)
        }
    if not results:
        parser.error("no workloads matched")
    rss_label = {
        None: "unavailable or disabled",
        "linux-rusage": "Linux RUSAGE_CHILDREN peak resident KiB",
    }.get(timer, "GNU time peak resident KiB")
    print(json.dumps({
        "platform": platform.platform(),
        "python": platform.python_version(),
        "rss": rss_label,
        "wall": "process startup, checking, setup, kernels and small checked output",
        "phase_scope": ("separate CLI samples; eval includes setup and output"
                        if args.phases else None),
        "machina_scope": ("optional phase-run counters; tracked bytes are not RSS"
                          if args.machina_metrics else None),
        "throughput_scope": "nominal checked logical cells or multiply-accumulates per end-to-end second",
        "policy": "inherited FLUX_* removed; arm env lists overrides; otherwise binary defaults",
        "runs": args.runs,
        "warmups": WARMUPS,
        "argv": sys.argv[1:],
        "arms": arm_records(arms, include_flags=True),
        "results": results,
    }, indent=2))


if __name__ == "__main__":
    main()
