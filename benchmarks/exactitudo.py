#!/usr/bin/env python3
"""Verify scaled exact workloads, optionally comparing two Flux binaries."""
import argparse
from fractions import Fraction
import hashlib
import json
from pathlib import Path
from random import Random
from tempfile import TemporaryDirectory

from common import expr_program, measurement, paired_samples, process_env, timed_cli, vector


def decimal_literal(coefficient, scale):
    if not scale:
        return f"{coefficient}d"
    digits = str(abs(coefficient)).zfill(scale + 1)
    return f"{'-' if coefficient < 0 else ''}{digits[:-scale]}.{digits[-scale:]}d"


def decimal_case(count, variant):
    rng = Random(86001)
    items = []
    for i in range(count):
        # Repeat signed factors deliberately: same numeric value, different
        # scales; the tag always records the original encounter order.
        number = rng.randrange(-23, 24)
        if variant == "wide":
            scale = [0, 2, 1024][i % 3]
            coefficient = number * 10 ** scale if i % 4 else number
        elif variant == "near":
            scale = 1024 + i % 5
            coefficient = number * 10 ** (scale - 1024)
        else:
            scale = 1024
            coefficient = number
        items.append((coefficient, scale, i))
    data = vector(f"({decimal_literal(c, s)}, {i}n)" for c, s, i in items)
    source = expr_program(f"rows := {data}\n",
                          ["(@: .2 (>:[.1] rows))", "(@: .2 (<:[.1] rows))"])
    key = lambda row: Fraction(row[0], 10 ** row[1])
    expected = "".join(vector(row[2] for row in sorted(items, key=key, reverse=reverse)) + "\n"
                       for reverse in (False, True))
    return source, expected


def numeric_case(count, rational):
    rng = Random(86002 if rational else 86003)
    numbers = [(rng.getrandbits(120) + 2**120) * (-1 if i % 3 == 0 else 1)
               for i in range(count)]
    if rational:
        den = [2**10, 3**8, 5**7, 7**5]
        values = [Fraction(n, den[i % 4]) for i, n in enumerate(numbers)]
        syntax = [f"(/ {x.numerator}z {x.denominator}z)" for x in values]
    else:
        values = numbers
        syntax = [f"{n}z" for n in numbers]
    source = expr_program(f"values := {vector(syntax)}\n", ["(+/ values)"])
    return source, f"{sum(values)}\n"


def profile(binary, path, expected, optimize):
    output, elapsed = timed_cli(
        binary, "profile", path, text=True, timeout=40,
        env=process_env({"FLUX_OPTIMIZE": str(optimize), "FLUX_MAX_WORK": "50000000"}),
    )
    if output.returncode or output.stdout != expected:
        raise RuntimeError(f"{binary}: status {output.returncode}, "
                           f"stdout {output.stdout[:200]!r}, stderr {output.stderr[:400]!r}")
    metrics = dict(line.split("\t", 1) for line in output.stderr.splitlines() if "\t" in line)
    return elapsed, {k: int(metrics[k]) for k in (
        "work_units", "tracked_peak_bytes", "tracked_cumulative_bytes",
        "wide_exact_cumulative_bytes",
    )}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("candidate", type=Path)
    p.add_argument("--baseline", type=Path)
    p.add_argument("--rows", type=int, nargs="+", default=[32, 256, 768])
    p.add_argument("--runs", type=int, default=1)
    args = p.parse_args()
    if any(not 1 <= n <= 2000 for n in args.rows) or not 1 <= args.runs <= 10:
        p.error("rows must be 1–2000 and runs 1–10")
    binaries = [("candidate", args.candidate.resolve())]
    if args.baseline:
        binaries.insert(0, ("baseline", args.baseline.resolve()))
    with TemporaryDirectory() as tmp:
        path = Path(tmp) / "exact.flx"
        for rows in args.rows:
            for lane in ("integer", "rational", "decimal-same", "decimal-near", "decimal-wide"):
                source, expected = (decimal_case(rows, lane.split("-")[-1])
                                    if lane.startswith("decimal") else numeric_case(rows, lane == "rational"))
                path.write_bytes(source.encode("ascii"))
                results = []
                for name, binary in binaries:
                    for optimize in (0, 1):
                        _, metrics = profile(binary, path, expected, optimize)
                        results.append({"binary": name, "optimize": optimize, **metrics})
                if len({row["work_units"] for row in results}) != 1:
                    raise RuntimeError(f"work diverged for {lane}/{rows}: {results}")
                if args.runs > 1:
                    probes = [lambda b=b: profile(b, path, expected, 1)[0] for _, b in binaries]
                    elapsed = dict(zip((name for name, _ in binaries),
                                       map(measurement, paired_samples(probes, args.runs))))
                else:
                    elapsed = {}
                print(json.dumps({"lane": lane, "rows": rows,
                                  "source_sha256": hashlib.sha256(source.encode("ascii")).hexdigest(),
                                  "metrics": results, "wall_ms": elapsed}), flush=True)


if __name__ == "__main__":
    main()
