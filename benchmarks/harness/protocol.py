"""Reusable subprocess, provenance and robust paired-estimation protocol."""

from dataclasses import dataclass
import json
from math import exp, log
import os
from pathlib import Path
import platform
import random
import re
from statistics import median
import subprocess
from time import perf_counter_ns

from .common import paired_samples, process_env, run_cli


LIMITS = {
    "FLUX_MAX_RANK": "16",
    "FLUX_MAX_ELEMENTS": "100000",
    "FLUX_MAX_MEMORY": "268435456",
    "FLUX_MAX_WORK": "1000000",
    "FLUX_MAX_EXACT_BITS": "1048576",
    "FLUX_MAX_NUMERIC_ITERATIONS": "100000",
    "FLUX_MAX_DEPTH": "128",
    "FLUX_MAX_FRAMES": "100000",
}
RESOURCE_KEYS = ("work_units", "input_bytes", "output_bytes")


def runtime_environment(policy, limits):
    """Opt out of inherited Flux profiling, preview/backend and authority knobs."""
    env = process_env({**limits, "FLUX_OPTIMIZE": str(policy), "LC_ALL": "C", "NO_COLOR": "1"})
    return {k: v for k, v in env.items() if not k.startswith(("LD_", "DYLD_"))}


@dataclass(frozen=True)
class Execution:
    binary: Path
    args: tuple[str, ...]
    cwd: Path
    environment: dict[str, str]
    timeout_s: float
    cpu: int | None = None

    def command(self):
        pin = ["taskset", "--cpu-list", str(self.cpu)] if self.cpu is not None else []
        return [*pin, str(self.binary), *self.args]

    def run(self):
        begin = perf_counter_ns()
        command = self.command()
        result = run_cli(command[0], *command[1:], cwd=self.cwd, env=self.environment,
                         timeout=self.timeout_s)
        return result, perf_counter_ns() - begin


def verify(execution, expected, *, profile=False):
    result, duration = execution.run()
    if result.returncode != 0 or result.stdout != expected or (result.stderr and not profile):
        raise RuntimeError(
            f"{execution.binary.name} {execution.args[0]}: expected exit 0 and exact stdout; "
            f"actual exit {result.returncode}, stdout {result.stdout[:260]!r}, "
            f"expected {expected[:260]!r}, stderr {result.stderr[:500]!r}"
        )
    return read_profile(result.stderr) if profile else duration


def read_profile(stderr):
    lines = stderr.decode("ascii").splitlines()
    if not lines or lines[0] != "Resource profile":
        raise ValueError("missing Resource profile header")
    parsed = {}
    for line in lines[1:]:
        if not re.fullmatch(r"[a-z0-9_]+\t[0-9]+", line):
            raise ValueError("malformed resource profile row")
        key, value = line.split("\t")
        if key in parsed:
            raise ValueError(f"duplicate resource profile field: {key}")
        parsed[key] = int(value)
    if not all(key in parsed for key in RESOURCE_KEYS):
        raise ValueError("incomplete resource profile: work and input/output bytes required")
    return parsed


def samples(a, b, count, warmup, start_with_b=False):
    """Alternate exact AB and BA pairs; warmups deliberately not in sample set."""
    probes = (b, a) if start_with_b else (a, b)
    if warmup:
        paired_samples(probes, warmup, warmup=False)
    first, second = paired_samples(probes, count, warmup=False)
    if start_with_b:
        first, second = second, first
    return [
        {"order": "BA" if (start_with_b ^ bool(i % 2)) else "AB", "a_ns": left, "b_ns": right}
        for i, (left, right) in enumerate(zip(first, second))
    ]


def percentile(values, fraction):
    ordered = sorted(values)
    offset = fraction * (len(ordered) - 1)
    low = int(offset)
    high = min(low + 1, len(ordered) - 1)
    return ordered[low] + (ordered[high] - ordered[low]) * (offset - low)


def ratio_interval(rows, *, seed, resamples):
    """Bootstrap median log(b/a) by pair within observed AB and BA strata."""
    groups = {order: [] for order in ("AB", "BA")}
    for row in rows:
        groups[row["order"]].append(log(row["b_ns"] / row["a_ns"]))
    rng = random.Random(seed)
    estimates = [
        median([item for group in groups.values() for item in rng.choices(group, k=len(group))])
        for _ in range(resamples)
    ]
    return tuple(percentile(estimates, p) for p in (0.025, 0.975))


def summarize(rows, *, seed, resamples):
    if not rows or any(type(row[k]) is not int or row[k] <= 0 for row in rows
                       for k in ("a_ns", "b_ns")):
        raise ValueError("paired timing samples must contain positive integer nanoseconds")
    ratios = [log(row["b_ns"] / row["a_ns"]) for row in rows]
    a, b = [[row[k] for row in rows] for k in ("a_ns", "b_ns")]
    center = median(ratios)
    a_median, b_median = median(a), median(b)
    lower, upper = ratio_interval(rows, seed=seed, resamples=resamples)
    return {
        "pairs": len(rows),
        "orders": {k: sum(row["order"] == k for row in rows) for k in ("AB", "BA")},
        "a_median_ns": a_median,
        "b_median_ns": b_median,
        "a_mad_ns": median(abs(x - a_median) for x in a),
        "b_mad_ns": median(abs(x - b_median) for x in b),
        "paired_median_log_ratio": center,
        "paired_mad_log_ratio": median(abs(x - center) for x in ratios),
        "paired_95pct_ci_log_ratio": [lower, upper],
        "paired_median_change_pct": (exp(center) - 1) * 100,
        "paired_95pct_ci_change_pct": [(exp(x) - 1) * 100 for x in (lower, upper)],
        "p90_absolute_log_ratio": percentile([abs(x) for x in ratios], 0.90),
    }


def regression_readout(aa, ab, noise_budget_pct):
    """Separate noisy workload observations from a change in either direction."""
    noise = aa["p90_absolute_log_ratio"]
    low, high = aa["paired_95pct_ci_log_ratio"]
    if not low <= 0 <= high:
        return {"verdict": "inconclusive", "reason": "A/A interval excludes no change",
                "noise_floor_pct": (exp(noise) - 1) * 100}
    floor_pct = (exp(noise) - 1) * 100
    if floor_pct > noise_budget_pct:
        return {"verdict": "inconclusive", "reason": "A/A noise exceeds declared budget",
                "noise_floor_pct": floor_pct}
    lower, upper = ab["paired_95pct_ci_log_ratio"]
    # Use the predeclared practically important effect as well as measured
    # noise, to avoid claiming changes too small to matter on a quiet host.
    cutoff = max(noise, log(1 + noise_budget_pct / 100))
    verdict = "regression" if lower > cutoff else "improvement" if upper < -cutoff else "unresolved"
    return {"verdict": verdict, "noise_floor_pct": floor_pct,
            "decision_threshold_pct": (exp(cutoff) - 1) * 100}


def strict_object(pairs):
    out = {}
    for key, value in pairs:
        if key in out:
            raise ValueError(f"duplicate JSON key {key}")
        out[key] = value
    return out


def read_build_receipt(path, binary_hash):
    data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=strict_object)
    if not isinstance(data, dict) or data.get("schema") != "flux-ferrum-build-v1":
        raise ValueError("expected flux-ferrum-build-v1 build receipt")
    if data.get("binary_sha256") != binary_hash:
        raise ValueError("build receipt does not match executable hash")
    if not isinstance(data.get("revision"), str) or not re.fullmatch(r"[0-9a-f]{40}", data["revision"]):
        raise ValueError("build receipt needs full git revision")
    if not isinstance(data.get("cargo_lock_sha256"), str) or not re.fullmatch(r"[0-9a-f]{64}", data["cargo_lock_sha256"]):
        raise ValueError("build receipt needs Cargo.lock SHA-256")
    for key in ("rustc_vv", "cargo_version", "target", "profile"):
        if not isinstance(data.get(key), str) or not data[key].strip():
            raise ValueError(f"build receipt needs {key}")
    if type(data.get("locked")) is not bool or type(data.get("clean")) is not bool:
        raise ValueError("build receipt needs boolean locked and clean fields")
    if not isinstance(data.get("rustflags"), list) or not all(isinstance(x, str) for x in data["rustflags"]):
        raise ValueError("build receipt needs rustflags string array")
    return data


def tool_output(argv, cwd=None):
    try:
        result = subprocess.run(argv, cwd=cwd, capture_output=True, timeout=10)
        if result.returncode == 0:
            return result.stdout.decode("utf-8", errors="replace").strip()
    except (OSError, subprocess.TimeoutExpired):
        pass
    return None


def certification_blockers(baseline, candidate, *, cpu, controlled, count, warmup,
                           check_only, host_ok=True):
    reasons = []
    if check_only:
        return ["correctness runs do not measure throughput"]
    if count < 21 or count % 2:
        reasons.append("need at least 21 pairs with exactly balanced AB/BA order")
    if warmup < 1:
        reasons.append("need warmup samples before each series")
    if cpu is None or not controlled:
        reasons.append("need CPU affinity and an explicitly controlled host")
    if not host_ok:
        reasons.append("host affinity or frequency policy changed while sampling")
    if baseline is None or candidate is None:
        reasons.append("need build receipts bound to both executable hashes")
    else:
        for key in ("cargo_lock_sha256", "rustc_vv", "cargo_version", "target"):
            if baseline[key] != candidate[key]:
                reasons.append(f"unmatched build provenance: {key}")
        for label, arm in (("baseline", baseline), ("candidate", candidate)):
            if not re.search(r"(?m)^release: 1\.85\.0$", arm["rustc_vv"]):
                reasons.append(f"{label} does not attest pinned rustc 1.85.0")
            if not arm["clean"] or not arm["locked"]:
                reasons.append(f"{label} is not a clean locked build")
            if arm["profile"] != "release" and not arm["profile"].startswith("ferrum-"):
                reasons.append(f"{label} does not attest a production release profile")
    return reasons


def read_host_file(path):
    try:
        return Path(path).read_text(encoding="ascii", errors="replace").strip()
    except OSError:
        return None


def host_snapshot(cpu):
    allowed = sorted(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else None
    try:
        load = os.getloadavg()
    except (AttributeError, OSError):
        load = None
    states = read_host_file("/proc/cpuinfo")
    model = re.search(r"(?m)^(?:model name|Hardware)\s*:\s*(.+)$", states or "")
    clock = Path(f"/sys/devices/system/cpu/cpu{cpu}/cpufreq") if cpu is not None else None
    return {
        "platform": platform.platform(),
        "architecture": platform.machine(),
        "cpu_model": model[1] if model else (platform.processor() or None),
        "logical_cpu_count": os.cpu_count(),
        "load_average": load,
        "runner_allowed_cpus": allowed,
        "requested_cpu": cpu,
        "cpu_governor": read_host_file(clock / "scaling_governor") if clock else None,
        "cpu_frequency_limits_khz": [read_host_file(clock / k) for k in
                                     ("scaling_min_freq", "scaling_max_freq")] if clock else None,
        "cgroup_cpu_quota": read_host_file("/sys/fs/cgroup/cpu.max"),
        "cgroup_cpu_stats": read_host_file("/sys/fs/cgroup/cpu.stat"),
        "cgroup_memory_limit_bytes": read_host_file("/sys/fs/cgroup/memory.max"),
    }


def profile_mismatches(a, b, *, compare_work):
    return {
        key: [a[key], b[key]] for key in RESOURCE_KEYS
        if (compare_work or key != "work_units") and a[key] != b[key]
    }
