#!/usr/bin/env python3
"""Paired measurements of inline exact storage and unchanged numeric kernels."""

import argparse
from fractions import Fraction
import json
from pathlib import Path
import platform
from statistics import median
from tempfile import TemporaryDirectory

from common import paired_samples, process_env, sha256
from memoria_ii import invoke, observe, timings


def q(value):
    return f"(/ {value.numerator}q {value.denominator}q)"


def decimal(coefficient):
    text = str(coefficient).zfill(5)
    return f"{text[:-4]}.{text[-4:]}d"


def case(name, defs, expression, expected):
    return name, f"""{defs}
! =>
    ? =>
        = ({expression}) {expected} : 0n
        _ : 1n
"""


def workloads(items):
    total = items * (items + 1) // 2
    yield case("sequence-integer", "", f"+/ (.. 1z {items}z)", f"{total}z")
    yield case(
        "small-rational",
        "fraction(x:z):q := / (:q x) 3q",
        f"+/ (@: fraction (.. 1z {items}z))",
        q(Fraction(total, 3)),
    )
    numerator, denominator = (1 << 100) + 3, (1 << 111) + 1
    yield case(
        "full-width-rational",
        f"fraction(x:z):q := / (+ (:q x) {numerator}q) {denominator}q",
        f"+/ (@: fraction (.. 1z {items}z))",
        q(Fraction(total + items * numerator, denominator)),
    )
    # Large scale-preserving decimals already use the leased wide path.
    # Hold field/atom count fixed across the two binaries, up to a smaller
    # size in this control to keep the work budget comparable.
    wide_items = min(256, items)
    coefficient = (1 << 145) + 600
    yield case(
        "wide-decimal",
        f"copy_value(x:z):d := {decimal(coefficient)}",
        f"+/ (@: copy_value (.. 1z {wide_items}z))",
        decimal(coefficient * wide_items),
    )
    yield case(
        "packed-integer",
        f"values := form [{items}n] (.. 1z {items}z)",
        "?! .: [] (+/ (* values 2z))",
        f"{2 * total}z",
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--items", type=int, default=4096)
    parser.add_argument("--runs", type=int, default=9)
    args = parser.parse_args()
    if not 1 <= args.items <= 8192 or args.runs < 3:
        parser.error("--items must be 1–8192 and --runs must be at least 3")
    binaries = tuple(p.resolve(strict=True) for p in (args.baseline, args.candidate))
    with TemporaryDirectory(prefix="flux-substantia-") as td:
        rows = []
        for name, source in workloads(args.items):
            fixture = Path(td) / f"{name}.flx"
            fixture.write_text(source, encoding="ascii")
            for optimize in (False, True):
                env = process_env({"FLUX_OPTIMIZE": str(int(optimize))})
                profiles = []
                for binary in binaries:
                    if invoke(binary, fixture, None, env):
                        raise RuntimeError(f"{name}: expected silent successful verification")
                    profiles.append(observe(binary, fixture, env))
                if profiles[0]["work_units"] != profiles[1]["work_units"]:
                    raise RuntimeError(f"{name}: logical work changed")
                samples = paired_samples(
                    [lambda b=b: timings(b, fixture, env) for b in binaries], args.runs,
                )
                record = {"workload": name, "optimized": optimize}
                for arm, profile, sample in zip(("before", "after"), profiles, samples):
                    record[arm] = {
                        "profile": profile,
                        "prepare_median_ns": int(median(s["prep_ns"] for s in sample)),
                        "eval_median_ns": int(median(s["eval_ns"] for s in sample)),
                        "eval_samples_ns": [s["eval_ns"] for s in sample],
                    }
                rows.append(record)
    print(json.dumps({
        "platform": platform.platform(),
        "items": args.items,
        "paired_samples": args.runs,
        "baseline_sha256": sha256(binaries[0]),
        "candidate_sha256": sha256(binaries[1]),
        "workloads": rows,
    }, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
