"""Verified paired timing, RSS, and phase sampling for Machina and Tabula."""
from dataclasses import dataclass, field
import hashlib
from itertools import repeat
import os
from pathlib import Path
import re
import signal
from statistics import median
import subprocess
import sys
from time import perf_counter_ns

from common import expr_program, process_env, run_cli, sha256, tupled as result


PHASE_KEYS = ("parse_ns", "resolve_ns", "infer_ns", "elaborate_ns", "eval_ns")
MACHINA_KEYS = ("plan_candidates", "plan_fused", "plan_replayed", "work_units", "tracked_peak_bytes")
MACHINA_EXTRA = ("tracked_alloc_bytes", "fused_output_cells")
WARMUPS = 1

# Match only runtime budget diagnostics, not type/parser errors or arbitrary
# crashes. In particular, a killed or panicking process is never a limit pass.
LIMIT_DIAGNOSTIC = re.compile(
    r"resource limit|array dimension exceeds|array element count exceeds|"
    r"runtime numeric iteration limit|prototype nesting or recursion limit|"
    r"collection limit|prototype range limit|(?:array |logical )?element (?:limit|budget)|"
    r"(?:tracked |working )?memory (?:limit|budget)|"
    r"(?:work|execution|runtime|evaluator|allocation|evaluation|fuel) "
    r"(?:limit|budget)(?: exhausted| exceeded)?|"
    r"(?:too many|excessive) (?:logical |array )?elements",
    re.IGNORECASE,
)


@dataclass(frozen=True)
class Workload:
    name: str
    group: str
    source: str
    expected: str
    mode: str = "run-hir"
    metadata: dict = field(default_factory=dict)


@dataclass(frozen=True)
class Arm:
    name: str
    binary: Path
    flags: tuple
    env: dict


def script(definitions, body, prints=1):
    return expr_program(definitions, repeat(body, prints))


def emit(name, group, definitions, steps, expressions, answers, *,
         repeat=1, **metadata):
    """Print only a small verification payload even for millions of cells."""
    if len(expressions) != len(answers):
        raise ValueError("workload verification width disagrees")
    body = ("{ " + steps + " " if steps else "") + result(*expressions)
    if steps:
        body += " }"
    return Workload(
        name,
        group,
        script(definitions, body, repeat),
        (result(*answers) + "\n") * repeat,
        metadata={"kernel_repeats": repeat, **metadata},
    )


def phase_metrics(stderr, *, strict=True):
    """Parse current phase timings, or the historical counter-only schema."""
    if not strict:
        return {key: int(value) for key, value in (line.split("\t") for line in stderr.splitlines())}
    timings = {}
    for line in stderr.splitlines():
        key, sep, value = line.partition("\t")
        if not sep or key not in (*PHASE_KEYS, *MACHINA_KEYS, *MACHINA_EXTRA) or key in timings or not value.isdecimal():
            return None
        timings[key] = int(value)
    keys = set(timings)
    counters = keys - set(PHASE_KEYS)
    if not set(PHASE_KEYS) <= keys or (counters and not set(MACHINA_KEYS) <= keys):
        return None
    return timings


def resource_failure(stderr):
    # Do not let code excerpts/comments relabel ordinary fatal errors.
    lines = stderr.splitlines()
    if not lines:
        return False
    primary = re.match(r"^(?:.*?: )?R0001: (.*)$", lines[0])
    return bool(primary and LIMIT_DIAGNOSTIC.search(primary.group(1)))


# Run one Flux child per wrapper, so Linux RUSAGE_CHILDREN is per run
# rather than a cumulative maximum across samples. Exclude Python's wrapper
# startup from wall time. GNU time is preferred if present.
RUSAGE_WRAPPER = """
import resource, subprocess, sys, time
from pathlib import Path
start = time.perf_counter_ns()
child = subprocess.run(sys.argv[2:])
elapsed = time.perf_counter_ns() - start
rss = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
Path(sys.argv[1]).write_text(f"{rss} {elapsed}", encoding="ascii")
if child.returncode < 0:
    raise SystemExit(128 - child.returncode)
raise SystemExit(child.returncode)
"""


def rss_tool(disabled):
    if disabled or sys.platform != "linux":
        return None
    path = Path("/usr/bin/time")
    if path.is_file():
        try:
            info = subprocess.run([str(path), "--version"], capture_output=True, timeout=3)
            if b"GNU" in info.stdout + info.stderr:
                return str(path)
        except (OSError, subprocess.TimeoutExpired):
            pass
    return "linux-rusage"


def timed(arm, workload, directory, source, timer, args, *, phase=False):
    cmd = [str(arm.binary), *arm.flags, "phases" if phase else workload.mode, source.name]
    rss_path = directory / "peak-rss.txt"
    if timer:
        rss_path.unlink(missing_ok=True)
    if timer == "linux-rusage":
        cmd = [sys.executable, "-c", RUSAGE_WRAPPER, str(rss_path), *cmd]
    elif timer:
        cmd = [timer, "-q", "-f", "%M", "-o", str(rss_path), "--", *cmd]
    begin = perf_counter_ns()
    environment = process_env(arm.env)
    if phase and getattr(args, "machina_metrics", False):
        environment["FLUX_MACHINA_METRICS"] = "1"
    with subprocess.Popen(
        cmd, cwd=directory, env=environment,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        text=True, encoding="utf-8", start_new_session=timer is not None,
    ) as process:
        try:
            stdout, stderr = process.communicate(timeout=args.timeout)
        except subprocess.TimeoutExpired:
            # Killing the RSS wrapper alone leaves its Flux child running.
            if timer:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            else:
                process.kill()
            process.communicate()
            if args.allow_timeouts:
                return {"status": "timeout", "seconds": args.timeout}
            raise
    wall_ms = (perf_counter_ns() - begin) / 1e6
    phases = phase_metrics(stderr) if phase else None
    invalid_diagnostics = phases is None if phase else bool(stderr)
    if process.returncode or stdout != workload.expected or invalid_diagnostics:
        if (
            args.allow_limits
            and process.returncode == 1
            and (not stdout or stdout.endswith("\n"))
            and workload.expected.startswith(stdout)
            and "panic" not in stderr.lower()
            and resource_failure(stderr)
        ):
            return {"status": "limited", "stderr": stderr.strip(),
                    "verified_output_lines": len(stdout.splitlines())}
        raise RuntimeError(
            f"{arm.name} {workload.name}: exit {process.returncode}\n"
            f"expected {workload.expected!r}; got {stdout!r}\n{stderr}"
        )
    peak_rss = None
    if timer and rss_path.exists():
        data = rss_path.read_text(encoding="ascii").split()
        if timer == "linux-rusage" and len(data) == 2:
            peak_rss, elapsed_ns = map(int, data)
            wall_ms = elapsed_ns / 1e6
        elif len(data) == 1 and data[0].isdigit():
            peak_rss = int(data[0])
    measured = {"status": "ok", "wall_ms": wall_ms, "peak_rss_kib": peak_rss}
    if phases is not None:
        measured["phase_ns"] = phases
    return measured


def summarize(samples):
    walls = [v["wall_ms"] for v in samples]
    rss = [v["peak_rss_kib"] for v in samples if v["peak_rss_kib"] is not None]
    result = {
        "status": "ok",
        "wall_median_ms": round(median(walls), 3),
        "wall_samples_ms": [round(x, 3) for x in walls],
        "rss_median_kib": median(rss) if rss else None,
        "rss_samples_kib": [v["peak_rss_kib"] for v in samples],
    }
    if "phase_ns" in samples[0]:
        phases = {key: [v["phase_ns"][key] for v in samples] for key in PHASE_KEYS}
        result["phase_samples_ns"] = phases
        result["phase_medians_ns"] = {key: round(median(values)) for key, values in phases.items()}
        counters = [key for key in (*MACHINA_KEYS, *MACHINA_EXTRA) if key in samples[0]["phase_ns"]]
        if counters:
            if any((set(v["phase_ns"]) - set(PHASE_KEYS)) != set(counters) for v in samples):
                raise RuntimeError("phase samples disagree about available Machina counters")
            metrics = {key: [v["phase_ns"][key] for v in samples] for key in counters}
            result["machina_samples"] = metrics
            result["machina_medians"] = {key: round(median(values)) for key, values in metrics.items()}
    return result


def sample_arms(workload, arms, directory, source, timer, args, *, phase=False):
    samples = {item.name: [] for item in arms}
    results = {}
    active = []
    for item in arms:
        if item.name == "reference-0.17" and workload.group == "mathesis":
            results[item.name] = {"status": "skipped", "reason": "not supported in Draft 0.17"}
            continue
        check = timed(item, workload, directory, source, timer, args, phase=phase)
        if check["status"] == "ok":
            active.append(item)
        else:
            results[item.name] = check
    # Warmup is also verified. Rotate/reverse, rather than always reheating
    # or cooling one binary first when there are more than two arms.
    for run in range(args.runs):
        order = active[run % len(active):] + active[:run % len(active)] if active else []
        if (run // max(len(active), 1)) % 2:
            order.reverse()
        for item in order:
            if item.name in results:
                continue
            data = timed(item, workload, directory, source, timer, args, phase=phase)
            if data["status"] != "ok":
                results[item.name] = {**data, "successful_samples": len(samples[item.name])}
            else:
                samples[item.name].append(data)
    for name, observations in samples.items():
        if name not in results:
            results[name] = summarize(observations)
    units = workload.metadata.get("throughput_units")
    if units is not None:
        for observation in results.values():
            if observation["status"] == "ok" and observation["wall_median_ms"] > 0:
                observation["nominal_units_per_s"] = round(units * 1000 / observation["wall_median_ms"])
    return results


def run_workload(workload, arms, directory, source, timer, args):
    source.write_text(workload.source, encoding="ascii")
    results = sample_arms(workload, arms, directory, source, timer, args)
    result = {
        "group": workload.group,
        "source_sha256": hashlib.sha256(workload.source.encode("ascii")).hexdigest(),
        **workload.metadata,
        "arms": results,
    }
    if getattr(args, "phases", False):
        # The phases CLI does not propagate a natural script exit status.
        # Verify ordinary execution before running it for timing.
        checked = [item for item in arms if results[item.name]["status"] == "ok"]
        if checked:
            result["phase_arms"] = sample_arms(
                workload, checked, directory, source, None, args, phase=True,
            )
    if getattr(args, "inspect_plans", False):
        candidate = next(item for item in arms if item.name == "after")
        plan = run_cli(
            candidate.binary, *candidate.flags, "plan", source.name, cwd=directory,
            env=process_env(candidate.env), text=True, encoding="utf-8",
            timeout=args.timeout, check=False,
        )
        if plan.returncode or plan.stderr:
            raise RuntimeError(f"{workload.name}: candidate plan inspection failed: {plan.stderr}")
        result["candidate_plan"] = plan.stdout
    return result


def arm_records(arms, *, include_flags=False):
    """Hash each executable once, even if multiple policies use it."""
    digests = {path: sha256(path) for path in dict.fromkeys(arm.binary for arm in arms)}
    return {
        arm.name: {
            "binary": str(arm.binary),
            "sha256": digests[arm.binary],
            **({"flags": arm.flags} if include_flags else {}),
            "env": arm.env,
        }
        for arm in arms
    }
