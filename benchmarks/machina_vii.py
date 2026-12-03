#!/usr/bin/env python3
"""Paired HIR execution baseline, with checked and silent workloads."""

import argparse
import json
import os
from pathlib import Path
import platform
import re
from statistics import median
import subprocess
from tempfile import TemporaryDirectory

from common import paired_samples, process_env, sha256

PHASES = ("parse_ns", "resolve_ns", "infer_ns", "elaborate_ns", "eval_ns")
COUNTERS = (
    "hir_dispatches", "lexical_lookups", "lexical_frame_probes", "lexical_value_clones",
    "type_queries", "type_evidence_hits", "instance_frames", "call_preparations",
    "direct_value_buffers", "checked_unary_value_buffers", "partial_backings",
    "shared_callable_copies", "user_closure_builds",
)


def case(name, defs, actual, expect, suffix="z"):
    return name, f"""{defs}
! =>
    ? =>
        = ({actual}) {expect}{suffix} : 0n
        _ : 1n
"""


def workloads():
    n = 8000
    total = n * (n + 1) // 2
    squares = n * (n + 1) * (2 * n + 1) // 6
    yield case(
        "tail-recursion",
        """loop(n:n, total:z):z := ? =>
    = n 0n : total
    _ : loop (- n 1n) (+ total 1z)
""",
        f"loop {n}n 0z", n,
    )
    yield case(
        "direct-scalar",
        """poly(x:z):z := + (* x x) (* 3z x)
loop(n:z, total:z):z := ? =>
    = n 0z : total
    _ : loop (- n 1z) (+ total (poly n))
""",
        f"loop {n}z 0z", squares + 3 * total,
    )
    yield case(
        "captured-callback",
        """factory(bias:z):z -> z := \\x -> + (* x x) bias
compute := factory 7z
""",
        f"+/ (@: compute (.. 1z {n}z))", squares + 7 * n,
    )
    yield case(
        "polymorphic-callback",
        """identity(x) := x
forward(f:~a -> ~a, xs:[~a]):[~a] := @: f xs
""",
        f"+/ (forward &identity (.. 1z {n}z))", total,
    )
    yield case(
        "aligned-callback",
        "",
        f"+/ (@:2 + (.. 1z {n}z) (.. 1z {n}z))", 2 * total,
    )
    yield case(
        "packed-expression",
        f"a := :r (form [{n}n] (.. 1z {n}z))\nb := + (* a 3r) 2r",
        "?! .: [] (+/ b)", 3 * total + 2 * n, "r",
    )
    # The independently predicted result is true at each sampled position.
    # Boundary and midpoint samples check the full-width fused/control pair
    # without introducing a scalar callback across the output.
    yield "fused-comparison", f"""a := :r (form [{n}n] (.. 1z {n}z))
b := <= (-: a) a
! =>
    ? =>
        && (== (dim b) [{n}n]) (&& (?! .: [1n] b) (&& (?! .: [{n // 2}n] b) (?! .: [{n}n] b))) : 0n
        _ : 1n
"""


def measure(binary, path, optimized, observed, *, numerical=False):
    settings = {"FLUX_OPTIMIZE": str(optimized)}
    if observed:
        settings["FLUX_EXECUTION_METRICS"] = "1"
    if numerical:
        settings["FLUX_MACHINA_METRICS"] = "1"
    proc = subprocess.run(
        [binary, "phases", path], check=True, capture_output=True, timeout=30,
        env=process_env(settings), text=True,
    )
    if proc.stdout:
        raise RuntimeError(f"{path.name} unexpectedly wrote {proc.stdout!r}")
    if not all(re.fullmatch(r"\w+\t\d+", line) for line in proc.stderr.splitlines()):
        raise RuntimeError(f"{path.name} unexpected phases output: {proc.stderr}")
    metrics = {key: int(value) for key, value in (line.split("\t") for line in proc.stderr.splitlines())}
    if not all(key in metrics for key in PHASES):
        raise RuntimeError(f"{path.name} missing phase timings")
    if set(COUNTERS).intersection(metrics) != (set(COUNTERS) if observed else set()):
        raise RuntimeError(f"{path.name} execution counters missing or not opt-in")
    return metrics


def record(path, binary, runs, policy):
    # phases does not propagate the script's natural exit status. The checked
    # silent run below validates the same fixture outside the sample window.
    subprocess.run(
        [binary, "run-hir", path], check=True, capture_output=True, timeout=30,
        env=process_env({"FLUX_OPTIMIZE": str(policy)}),
    )
    plain, observed = paired_samples(
        [lambda: measure(binary, path, policy, enabled) for enabled in (False, True)],
        runs,
    )
    combined = measure(binary, path, policy, True, numerical=True)
    counts = {key: value for key, value in combined.items() if key not in PHASES}
    if any(any(sample[key] != counts[key] for key in COUNTERS) for sample in observed):
        raise RuntimeError(f"{path.name} nondeterministic instrumented counts")
    return {
        "name": path.stem,
        "source_sha256": sha256(path),
        "optimized": bool(policy),
        "ordinary_median_ns": {key: median(row[key] for row in plain) for key in PHASES},
        "observed_median_ns": {key: median(row[key] for row in observed) for key in PHASES},
        "ordinary_eval_samples_ns": [row["eval_ns"] for row in plain],
        "observed_eval_samples_ns": [row["eval_ns"] for row in observed],
        "counters": counts,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--runs", type=int, default=7)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    binary = args.binary.resolve()
    report = {
        "platform": platform.platform(),
        "flux_version": subprocess.check_output([binary, "--version"], text=True).strip(),
        "binary_sha256": sha256(binary),
        "pairs": args.runs,
        "starting_load_average": os.getloadavg() if hasattr(os, "getloadavg") else None,
        "workloads": [],
    }
    with TemporaryDirectory(prefix="machina-vii-") as temporary:
        for name, source in workloads():
            path = Path(temporary, name + ".flx")
            path.write_text(source, encoding="ascii")
            for policy in (0, 1):
                report["workloads"].append(record(path, binary, args.runs, policy))
    report["ending_load_average"] = os.getloadavg() if hasattr(os, "getloadavg") else None
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
