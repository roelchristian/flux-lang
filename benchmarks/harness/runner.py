#!/usr/bin/env python3
"""Ferrum Mensura: audited corpus plus paired end-to-end wall observations."""

import argparse
from fnmatch import fnmatchcase
import hashlib
import json
import math
import os
from pathlib import Path
import random
import shutil
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import time_ns

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from harness.common import paired_samples, sha256
from harness.corpus import ROOT, MANIFEST, cases
from harness.protocol import (Execution, LIMITS, certification_blockers, host_snapshot,
                      profile_mismatches, read_build_receipt, regression_readout,
                      runtime_environment, samples, summarize, tool_output, verify)


SCHEMA = "flux-ferrum-timing-v1"


def arguments(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path, help="Flux binary for a single development measurement")
    parser.add_argument("--baseline", type=Path, help="baseline Flux binary for paired comparison")
    parser.add_argument("--candidate", type=Path, help="candidate Flux binary for paired comparison")
    parser.add_argument("--mode", choices=("development", "qualification"), default="development")
    parser.add_argument("--group", action="append", default=[], help="workload group, e.g. tensor or streams")
    parser.add_argument("--size", choices=("small", "medium", "large", "all"), help="generated scale; authored cases always use reference size")
    parser.add_argument("--list", action="store_true", help="list selected workload identifiers without invoking Flux")
    parser.add_argument("--baseline-build", type=Path, help="build receipt JSON bound to binary SHA-256")
    parser.add_argument("--candidate-build", type=Path, help="build receipt JSON bound to binary SHA-256")
    parser.add_argument("--case", action="append", default=[], metavar="GLOB", help="match full family/size identifier")
    parser.add_argument("--policy", choices=(0, 1), type=int, action="append", help="Flux optimization policy (development: 1; qualification: both)")
    parser.add_argument("--pairs", type=int, help="sample pairs (default: 5 development, 22 qualification)")
    parser.add_argument("--warmup", type=int, help="discarded warmup pairs per series")
    parser.add_argument("--bootstrap", type=int, default=4000, help="stratified pair bootstrap resamples")
    parser.add_argument("--seed", type=int, default=4567)
    parser.add_argument("--timeout-s", type=float, default=60)
    parser.add_argument("--noise-budget-pct", type=float, default=3.0)
    parser.add_argument("--cpu", type=int, help="pin all child probes to an allowed Linux logical CPU")
    parser.add_argument("--controlled-host", metavar="NOTE", help="attest host controls (affinity, isolation, power, interference)")
    parser.add_argument("--check-only", action="store_true", help="exercise chosen CLI oracles without timing")
    parser.add_argument("--require-certified", action="store_true", help="exit 3 unless every row qualifies for controlled analysis")
    parser.add_argument("--allow-work-change", action="store_true", help="record work differences; do not certify as equivalent logical work")
    parser.add_argument("--limit", action="append", default=[], metavar="FLUX_MAX_*=N",
                        help="override only listed runtime limits on both binaries")
    parser.add_argument("--output", type=Path, help="write raw JSON report here instead of stdout")
    args = parser.parse_args(argv)
    args.pairs = args.pairs if args.pairs is not None else (22 if args.mode == "qualification" else 5)
    args.warmup = args.warmup if args.warmup is not None else (2 if args.mode == "qualification" else 1)
    args.size = args.size or ("all" if args.mode == "qualification" else "medium")
    if args.binary:
        if args.baseline or args.candidate:
            parser.error("choose a positional binary or --baseline and --candidate")
        args.candidate = args.binary
    elif not args.list and not (args.baseline and args.candidate):
        parser.error("provide a binary, or both --baseline and --candidate")
    args.comparison = args.baseline is not None
    if args.mode == "qualification" and not args.comparison and not args.list:
        parser.error("qualification needs --baseline and --candidate")
    if args.mode == "development" and (args.require_certified or args.baseline_build or args.candidate_build or args.controlled_host):
        parser.error("build receipts, host attestations and --require-certified require --mode qualification")
    if not 1 <= args.pairs <= 1000 or not 0 <= args.warmup <= 100:
        parser.error("expected 1–1000 pairs and 0–100 warmups")
    if not 200 <= args.bootstrap <= 100000:
        parser.error("expected 200–100000 bootstrap iterations")
    if not all(math.isfinite(v) and v > 0 for v in (args.timeout_s, args.noise_budget_pct)):
        parser.error("timeout and noise budget must be positive and finite")
    if args.controlled_host is not None and not args.controlled_host.strip():
        parser.error("--controlled-host needs a nonempty control description")
    if args.check_only and args.require_certified:
        parser.error("--check-only cannot certify throughput")
    if args.cpu is not None and (args.cpu < 0 or not hasattr(os, "sched_getaffinity")
                                 or args.cpu not in os.sched_getaffinity(0)
                                 or shutil.which("taskset") is None):
        parser.error("requested CPU must be available to this process with Linux taskset installed")
    args.limits = dict(LIMITS)
    seen = set()
    for limit in args.limit:
        key, sep, value = limit.partition("=")
        if key not in LIMITS or not sep or not value.isascii() or not value.isdecimal() or not int(value):
            parser.error(f"unknown or invalid runtime limit: {limit}")
        if key in seen:
            parser.error(f"duplicate runtime limit: {key}")
        seen.add(key)
        args.limits[key] = value
    args.policy = sorted(set(args.policy or ((0, 1) if args.mode == "qualification" else (1,))))
    for key in ("baseline", "candidate"):
        if getattr(args, key) is None:
            continue
        value = getattr(args, key).resolve()
        if not value.is_file() or not os.access(value, os.X_OK):
            parser.error(f"{key} must be an executable file")
        setattr(args, key, value)
    if args.output and (args.output.exists() or args.output.is_symlink()):
        parser.error("output file already exists; choose a different path")
    return args


def artifact(binary, receipt_path):
    digest = sha256(binary)
    receipt = read_build_receipt(receipt_path, digest) if receipt_path else None
    version = tool_output([binary, "--version"])
    if not version:
        raise RuntimeError(f"{binary}: cannot verify Flux version")
    return {
        "binary": str(binary), "binary_sha256": digest, "flux_version": version,
        "receipt_sha256": sha256(receipt_path) if receipt_path else None,
        "build": receipt,
    }


def fixture_identity(case):
    return {
        "source_sha256": sha256(case.source),
        "expected_stdout_sha256": hashlib.sha256(case.expected).hexdigest(),
        "oracle_sha256": sha256(case.oracle),
        "additional_inputs_sha256": {path.name: sha256(path) for path in case.inputs},
    }


def invoke(case, policy, args, start_order):
    row = {
        "case": case.id, "family": case.family, "size": case.size, "items": case.items,
        "item_unit": case.unit, "optimize": policy, **fixture_identity(case),
    }
    env = runtime_environment(policy, args.limits)

    def execution(binary, mode):
        return Execution(binary, (mode, case.source.name), case.source.parent,
                         env, args.timeout_s, args.cpu)

    binaries = [args.baseline, args.candidate] if args.comparison else [args.candidate]
    executions = [execution(path, "run-hir") for path in binaries]
    for item in executions:
        verify(item, case.expected)
    if not args.comparison:
        row["independent_oracle"] = "pass"
        row["resource_profiles"] = {"candidate": verify(execution(args.candidate, "profile"), case.expected, profile=True)}
        row["work_units_comparable"] = None
        if not args.check_only:
            probe = lambda: verify(executions[0], case.expected)
            if args.warmup:
                paired_samples((probe,), args.warmup, warmup=False)
            timings, = paired_samples((probe,), args.pairs, warmup=False)
            row["series"] = {"single": [{"duration_ns": value} for value in timings]}
            row["summaries"] = {"single": {"samples": len(timings), "median_ns": median(timings),
                                            "mad_ns": median(abs(value - median(timings)) for value in timings)}}
            row["median_items_per_s"] = {"candidate": case.items * 1e9 / median(timings)}
        if any(row[key] != value for key, value in fixture_identity(case).items()):
            raise RuntimeError("fixture, oracle or dependency changed during sampling")
        return row
    a, b = executions
    row["independent_oracle"] = "pass"
    profiles = [verify(execution(path, "profile"), case.expected, profile=True)
                for path in binaries]
    row["resource_profiles"] = dict(zip(("baseline", "candidate"), profiles))
    changes = profile_mismatches(*profiles, compare_work=not args.allow_work_change)
    if changes:
        raise RuntimeError(f"observable resource profile differs: {changes}")
    row["work_units_comparable"] = profiles[0]["work_units"] == profiles[1]["work_units"]
    if args.check_only:
        if any(row[key] != value for key, value in fixture_identity(case).items()):
            raise RuntimeError("fixture, oracle or dependency changed during verification")
        return row
    begin = time_ns()
    aa = samples(lambda: verify(a, case.expected), lambda: verify(a, case.expected),
                 args.pairs, args.warmup, start_order)
    ab = samples(lambda: verify(a, case.expected), lambda: verify(b, case.expected),
                 args.pairs, args.warmup, not start_order)
    row["series"] = {"began_utc_unix_ns": begin, "ended_utc_unix_ns": time_ns(),
                     "aa": aa, "ab": ab}
    validate_fixture = fixture_identity(case)
    if any(row[key] != value for key, value in validate_fixture.items()):
        raise RuntimeError("fixture, oracle or dependency changed during sampling")
    row["summaries"] = {
        name: summarize(data, seed=args.seed, resamples=args.bootstrap)
        for name, data in (("aa", aa), ("ab", ab))
    }
    row["median_items_per_s"] = {
        arm: case.items * 1e9 / row["summaries"]["ab"][sample]
        for arm, sample in (("baseline", "a_median_ns"), ("candidate", "b_median_ns"))
    }
    row["analysis"] = regression_readout(row["summaries"]["aa"], row["summaries"]["ab"],
                                         args.noise_budget_pct)
    return row


def choose_cases(directory, globs, groups=(), size="all"):
    workloads = cases(directory)
    for pattern in globs:
        if not any(fnmatchcase(case.id, pattern) for case in workloads):
            raise ValueError(f"case selector matched nothing: {pattern!r}")
    for group in groups:
        if not any(case.group == group for case in workloads):
            raise ValueError(f"unknown workload group: {group!r}")
    selected = [case for case in workloads
                if (not globs or any(fnmatchcase(case.id, pattern) for pattern in globs))
                and (not groups or case.group in groups)
                and (size == "all" or case.size in (size, "reference"))]
    if not selected:
        raise ValueError("workload selectors have no cases in common")
    return selected


def throttled(host):
    data = (host["cgroup_cpu_stats"] or "").splitlines()
    for field in data:
        key, _, value = field.partition(" ")
        if key == "nr_throttled":
            return int(value) if value.isdecimal() else None
    return None


def runner_inputs():
    return {path.name: sha256(path) for path in (
        ROOT / "benchmarks" / "run.py", Path(__file__),
        Path(__file__).with_name("corpus.py"), Path(__file__).with_name("protocol.py"),
        MANIFEST, Path(__file__).with_name("common.py"), ROOT / "Cargo.lock",
    )}


def report(args):
    host_start = host_snapshot(args.cpu)
    fingerprint = runner_inputs()
    result = {
        "schema": SCHEMA,
        "regime": "end-to-end CLI run-hir (startup, compilation, execution, rendering, exit)",
        "mode": args.mode,
        "measurement": "correctness-only" if args.check_only else "subprocess-wall",
        "comparison": args.comparison,
        "requested_host_class": "operator-attested-controlled" if args.controlled_host else "shared-or-unattested",
        "host_controls": args.controlled_host,
        "begin_utc_unix_ns": time_ns(),
        "host_start": host_start,
        "manifest_sha256": sha256(MANIFEST),
        "runner": {"revision": tool_output(["git", "rev-parse", "HEAD"], ROOT),
                   "cargo_lock_sha256": fingerprint["Cargo.lock"],
                   "input_sha256": fingerprint,
                   "python_version": sys.version.split()[0],
                   "local_rustc_vv": tool_output(["rustc", "-vV"]),
                   "local_cargo_version": tool_output(["cargo", "--version"])},
        "runtime_limits": args.limits,
        "work_contract": "record-work-units-only" if args.allow_work_change else "match-work-units",
        "options": {"pairs_per_series": args.pairs, "warmup_pairs_per_series": args.warmup,
                    "bootstraps": args.bootstrap, "seed": args.seed, "policies": args.policy,
                    "timeout_s": args.timeout_s, "noise_budget_pct": args.noise_budget_pct,
                    "case_selectors": args.case, "groups": args.group, "size": args.size},
        "artifacts": {},
        "workloads": [],
        "errors": [],
        "certified": False,
    }
    try:
        artifacts = result["artifacts"]
        for label in (("baseline", "candidate") if args.comparison else ("candidate",)):
            artifacts[label] = artifact(getattr(args, label), getattr(args, label + "_build"))
        with TemporaryDirectory(prefix="flux-ferrum-") as folder:
            rng = random.Random(args.seed)
            workloads = choose_cases(Path(folder), args.case, args.group, args.size)
            # Run each corpus-owned static oracle once, outside any timed subprocess.
            for oracle in sorted({case.oracle for case in workloads if case.size == "reference"}):
                checked = subprocess.run([sys.executable, "-I", "-B", str(oracle)], cwd=ROOT,
                                         capture_output=True, timeout=args.timeout_s)
                if checked.returncode or checked.stderr:
                    raise RuntimeError(f"independent oracle {oracle.name} failed: {checked.stderr[:500]!r}")
            for case in workloads:
                for policy in args.policy:
                    try:
                        row = invoke(case, policy, args, bool(rng.getrandbits(1)))
                        result["workloads"].append(row)
                    except (ValueError, OSError, RuntimeError, subprocess.TimeoutExpired) as error:
                        result["errors"].append({"case": case.id, "optimize": policy, "reason": str(error)})
        for label in (("baseline", "candidate") if args.comparison else ("candidate",)):
            if sha256(getattr(args, label)) != artifacts[label]["binary_sha256"]:
                result["errors"].append({"reason": f"{label} executable changed during run"})
    except (ValueError, OSError, RuntimeError, subprocess.TimeoutExpired) as error:
        result["errors"].append({"reason": str(error)})
    if runner_inputs() != fingerprint:
        result["errors"].append({"reason": "measurement runner inputs changed during run"})
    end = host_snapshot(args.cpu)
    result["host_end"] = end
    result["end_utc_unix_ns"] = time_ns()
    host_keys = ("runner_allowed_cpus", "cpu_governor", "cpu_frequency_limits_khz", "cgroup_cpu_quota")
    blockers = certification_blockers(
        result["artifacts"].get("baseline", {}).get("build"),
        result["artifacts"].get("candidate", {}).get("build"),
        cpu=args.cpu, controlled=bool(args.controlled_host), count=args.pairs,
        warmup=args.warmup, check_only=args.check_only,
        host_ok=all(host_start[key] == end[key] for key in host_keys),
    )
    began_throttled, ended_throttled = throttled(host_start), throttled(end)
    if began_throttled is not None and ended_throttled is not None and ended_throttled > began_throttled:
        blockers.append("cgroup reported CPU throttling during sampling")
    if args.mode == "development":
        blockers = ["development measurements do not certify release performance"]
    if args.allow_work_change:
        blockers.append("logical work equality not required for this run")
    if result["errors"]:
        blockers.append("semantic, artifact, or sampling verification failed")
    result["certification_blockers"] = blockers
    for row in result["workloads"]:
        row["qualified"] = (not blockers and "analysis" in row
                            and row["analysis"]["verdict"] != "inconclusive")
        # A shared-run verdict is a descriptive comparison, not a certified claim.
        row["interpretation"] = ("controlled-analysis" if row["qualified"] else
                                 "correctness-only" if args.check_only else "observation-only")
    result["certified"] = bool(result["workloads"]) and all(row["qualified"] for row in result["workloads"])
    return result


def main(argv=None):
    args = arguments(argv)
    if args.list:
        with TemporaryDirectory(prefix="flux-workloads-") as folder:
            try:
                for case in choose_cases(Path(folder), args.case, args.group, args.size):
                    print(f"{case.id}\t{case.group}\t{case.items} {case.unit}")
            except (ValueError, OSError) as error:
                print(str(error), file=sys.stderr)
                return 1
        return 0
    result = report(args)
    payload = json.dumps(result, indent=2, allow_nan=False) + "\n"
    if args.output:
        try:
            with args.output.open("x", encoding="utf-8") as destination:
                destination.write(payload)
        except OSError as error:
            print(f"Ferrum report could not be written: {error}", file=sys.stderr)
            return 1
    else:
        sys.stdout.write(payload)
    if result["errors"]:
        return 1
    if args.require_certified and not result["certified"]:
        return 3
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
