"""Optional per-process Linux perf measurements for Ferrum.

The timed run is not a perf-wrapped invocation. An unsupported counter is
never substituted with a time, zero, an extrapolation, or a different event.
"""
from __future__ import annotations

import argparse
from dataclasses import asdict, dataclass
from decimal import Decimal, InvalidOperation
import json
import math
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time


@dataclass(frozen=True)
class Group:
    name: str
    events: tuple[str, ...]
    grouped: bool = False


GROUPS = (
    Group("core", ("cycles:u", "instructions:u"), True),
    Group("branch", ("branches:u", "branch-misses:u"), True),
    Group("l1_data", ("L1-dcache-load-misses:u",)),
    Group("last_level", ("LLC-load-misses:u",)),
    Group("l1_instruction", ("L1-icache-load-misses:u",)),
    Group("data_tlb", ("dTLB-load-misses:u",)),
    Group("software", ("page-faults", "context-switches")),
)


@dataclass(frozen=True)
class Counter:
    event: str
    status: str
    value: int | None = None
    reported_value: int | None = None
    running_ns: int | None = None
    running_percent: float | None = None


@dataclass(frozen=True)
class Execution:
    status: int | None
    stdout: bytes
    stderr: bytes
    elapsed_ns: int
    peak_rss_kib: int | None
    rss_method: str | None
    status_reason: str | None = None


@dataclass(frozen=True)
class PerfPass:
    group: str
    status: str
    counters: tuple[Counter, ...]
    returncode: int | None = None
    diagnostic: str | None = None


@dataclass(frozen=True)
class PerfProbe:
    status: str
    reason: str | None = None
    executable: str | None = None
    control: PerfPass | None = None
    software_control: PerfPass | None = None


@dataclass(frozen=True)
class Measurement:
    execution: Execution
    perf: PerfProbe
    passes: tuple[PerfPass, ...]

    def to_record(self) -> dict:
        timing = asdict(self.execution)
        # Actual application output remains on execution for comparison.
        # It is not a counter field or an incidental JSON side effect.
        del timing["stdout"], timing["stderr"]
        timing["clock"] = "monotonic"
        return {
            "timing": timing,
            "perf": asdict(self.perf),
            "passes": [asdict(item) for item in self.passes],
            "ratios": derived_ratios(self.passes),
        }


_COUNT = re.compile(r"[0-9]{1,32}(?:\.0{1,8})?\Z")
_PERF_ALIASES = {
    "branch-instructions": "branches",
    "cpu-cycles": "cycles",
    "faults": "page-faults",
    "cs": "context-switches",
}


def _event_key(raw: str) -> str:
    label = raw.strip()
    if "/" in label:
        # perf on hybrid hosts may qualify an event with its PMU. A single
        # row is usable; multiple rows stay ambiguous rather than summed.
        parts = label.split("/")
        if len(parts) != 3 or not parts[0].startswith("cpu") or parts[2] not in ("", "u"):
            return label
        label = parts[1]
    label = label.removesuffix(":u")
    return _PERF_ALIASES.get(label, label)


def _count(raw: str) -> int | None:
    if not _COUNT.fullmatch(raw):
        return None
    return int(raw.split(".", 1)[0])


def _percentage(raw: str) -> Decimal | None:
    raw = raw.removesuffix("%")
    if not re.fullmatch(r"[0-9]{1,3}(?:\.[0-9]{1,12})?", raw):
        return None
    try:
        value = Decimal(raw)
    except InvalidOperation:
        return None
    return value if 0 <= value <= 100 else None


def parse_perf_stat(data: str, events: tuple[str, ...]) -> tuple[Counter, ...]:
    """Parse noninterval, non-per-CPU perf stat -x ';' rows by event name."""
    expected = {_event_key(event): event for event in events}
    found: dict[str, Counter] = {}
    for line in data.splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        cols = [part.strip() for part in line.split(";")]
        if len(cols) < 3:
            continue
        event = expected.get(_event_key(cols[2]))
        if event is None:
            # perf also emits elapsed-time, user/system time, and derived
            # metrics. They are not observations of a requested counter.
            continue
        if event in found:
            found[event] = Counter(event, "ambiguous")
            continue
        raw = cols[0]
        if raw == "<not supported>":
            found[event] = Counter(event, "not_supported")
            continue
        if raw == "<not counted>":
            found[event] = Counter(event, "not_counted")
            continue
        count = _count(raw)
        runtime = _count(cols[3]) if len(cols) > 3 else None
        percent = _percentage(cols[4]) if len(cols) > 4 else None
        if count is None:
            status = "malformed"
        elif percent is None or runtime is None or runtime == 0:
            status = "coverage_unavailable"
        elif percent < 100:
            status = "multiplexed"
        else:
            status = "ok"
        found[event] = Counter(
            event, status, count if status == "ok" else None, count, runtime,
            float(percent) if percent is not None else None,
        )
    return tuple(found.get(event, Counter(event, "missing")) for event in events)


def derived_ratios(passes: tuple[PerfPass, ...]) -> dict[str, float | None]:
    def ratio(group: str, numerator: str, denominator: str) -> float | None:
        rows = [item for item in passes if item.group == group]
        if len(rows) != 1 or rows[0].status not in ("ok", "partial"):
            return None
        eligible = {item.event: item for item in rows[0].counters if item.status == "ok"}
        a, b = eligible.get(numerator), eligible.get(denominator)
        if (a is None or b is None or a.value is None or b.value in (None, 0)
                or a.running_ns != b.running_ns):
            return None
        return a.value / b.value

    return {
        "instructions_per_cycle": ratio("core", "instructions:u", "cycles:u"),
        "branch_miss_fraction": ratio("branch", "branch-misses:u", "branches:u"),
    }


def _kill(process: subprocess.Popen) -> None:
    try:
        if os.name == "posix":
            os.killpg(process.pid, signal.SIGKILL)
        else:
            process.kill()
    except ProcessLookupError:
        pass


def _wait4(process: subprocess.Popen, timeout_s: float):
    """Read Linux per-child RSS without using cumulative RUSAGE_CHILDREN."""
    completed = threading.Event()
    expired = threading.Event()

    def cancel() -> None:
        if not completed.is_set():
            expired.set()
            _kill(process)

    timer = threading.Timer(timeout_s, cancel)
    timer.start()
    try:
        _, status, usage = os.wait4(process.pid, 0)
        ended = time.perf_counter_ns()
        completed.set()
        process.returncode = os.waitstatus_to_exitcode(status)
        return ended, usage.ru_maxrss, expired.is_set()
    finally:
        timer.cancel()
        timer.join()


def _capture(argv, *, cwd, env, timeout_s, rss=False) -> Execution:
    if not math.isfinite(timeout_s) or timeout_s <= 0:
        raise ValueError("timeout_s must be positive and finite")
    with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as error:
        started = time.perf_counter_ns()
        try:
            process = subprocess.Popen(
                argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                stdout=output, stderr=error, start_new_session=os.name == "posix",
            )
        except OSError as why:
            return Execution(None, b"", str(why).encode(), time.perf_counter_ns() - started,
                             None, None, "launch_error")
        peak = None
        rss_method = None
        timed_out = False
        reason = None
        try:
            if rss and sys.platform.startswith("linux") and hasattr(os, "wait4"):
                ended, peak, timed_out = _wait4(process, timeout_s)
                rss_method = "linux_wait4_ru_maxrss"
            else:
                try:
                    process.wait(timeout=timeout_s)
                    ended = time.perf_counter_ns()
                except subprocess.TimeoutExpired:
                    timed_out = True
                    _kill(process)
                    process.wait()
                    ended = time.perf_counter_ns()
        except OSError:
            _kill(process)
            process.wait()
            ended = time.perf_counter_ns()
            reason = "wait_error"
        except BaseException:
            _kill(process)
            process.wait()
            raise
        output.seek(0)
        error.seek(0)
        return Execution(
            process.returncode, output.read(), error.read(), ended - started,
            peak if not timed_out else None, rss_method if not timed_out else None,
            "timeout" if timed_out else reason,
        )


def run_timed(argv, *, cwd=None, env=None, timeout_s=30.0) -> Execution:
    """Uninstrumented elapsed time; Linux wait4 RSS or explicit no RSS."""
    return _capture(argv, cwd=cwd, env=env, timeout_s=timeout_s, rss=True)


def _environment(env) -> dict[str, str]:
    # Both the uninstrumented and perf passes use this exact environment
    # so decimal separators never vary with the user's locale.
    return dict(os.environ if env is None else env, LC_ALL="C")


def _perf_command(executable: str, group: Group, output: Path, argv) -> list:
    flags = [executable, "stat", "--no-big-num", "--no-scale", "-x", ";", "-o", str(output)]
    if group.grouped:
        flags += ["-e", "{" + ",".join(group.events) + "}"]
    else:
        for event in group.events:
            flags += ["-e", event]
    return [*flags, "--", *argv]


def _diagnostics(text: str) -> str | None:
    # Keep concise tool diagnostics; counter rows and application stdout
    # already have dedicated fields.
    lines = [line.strip() for line in text.splitlines()
             if line.strip() and ";" not in line and not line.lstrip().startswith("#")]
    return "\n".join(lines)[:500] or None


def _unavailable(group: Group, reason: str, returncode=None, diagnostic=None) -> PerfPass:
    return PerfPass(group.name, reason, tuple(Counter(event, reason) for event in group.events),
                    returncode, diagnostic)


def _tool_reason(diagnostic: str | None) -> str | None:
    desc = (diagnostic or "").lower()
    if any(p in desc for p in ("permission denied", "no permission", "operation not permitted",
                               "perf_event_paranoid", "access to performance monitoring")):
        return "permission_denied"
    if "event syntax error" in desc or "not supported" in desc:
        return "not_supported"
    if "disable grouping" in desc or "grouping disabled" in desc:
        return "grouping_unavailable"
    return None


def _perf_pass(executable, group, argv, *, cwd, env, timeout_s, reference=None,
               capture=_capture) -> PerfPass:
    with tempfile.TemporaryDirectory(prefix="ferrum-perf-") as work:
        output = Path(work) / "stat.txt"
        run = capture(_perf_command(executable, group, output, argv),
                      cwd=cwd, env=env, timeout_s=timeout_s)
        data = output.read_text(encoding="utf-8", errors="replace") if output.exists() else ""
    extra_error = run.stderr if reference is None or run.stderr != reference.stderr else b""
    diagnostic = _diagnostics(data + "\n" + extra_error.decode("utf-8", errors="replace"))
    if run.status_reason:
        return _unavailable(group, run.status_reason, run.status, diagnostic)

    counters = parse_perf_stat(data, group.events)
    if reason := _tool_reason(diagnostic):
        # A quiet expected nonzero exit can coincide with a perf launch
        # failure. Recognize explicit tool diagnostics even in that case.
        if reason != "not_supported" or not any(c.status == "ok" for c in counters):
            return _unavailable(group, reason, run.status, diagnostic)
    if reference is not None and (run.status, run.stdout, run.stderr) != (
        reference.status, reference.stdout, reference.stderr
    ):
        # perf can fail before launching the target. Do not publish counts
        # attributed to a different execution merely because the log parsed.
        return _unavailable(group, "workload_mismatch", run.status, diagnostic)
    if reference is None and run.status != 0:
        return _unavailable(group, "probe_failed", run.status, diagnostic)
    valid = sum(item.status == "ok" for item in counters)
    status = "ok" if valid == len(counters) else "partial" if valid else "unavailable"
    return PerfPass(group.name, status, counters, run.status, diagnostic)


def probe_perf(*, cwd=None, env=None, timeout_s=3.0, executable=None,
               capture=_capture) -> PerfProbe:
    """Probe a controlled child only; do not change permissions or sysctls."""
    if not sys.platform.startswith("linux"):
        return PerfProbe("unavailable", "not_linux")
    env = _environment(env)
    if executable is None:
        executable = shutil.which("perf", path=env.get("PATH", os.defpath))
    if executable is None:
        return PerfProbe("unavailable", "perf_not_found")
    true = shutil.which("true", path=os.defpath)
    child = [true] if true else [sys.executable, "-I", "-c", "pass"]
    probe = _perf_pass(executable, GROUPS[0], child, cwd=cwd, env=env,
                       timeout_s=timeout_s, capture=capture)
    if probe.status == "permission_denied":
        # In some configurations the hardware PMU and kernel software
        # events do not have the same access policy. Probe the latter on a
        # controlled child, never as a blind retry of the real workload.
        software = _perf_pass(executable, GROUPS[-1], child, cwd=cwd, env=env,
                              timeout_s=timeout_s, capture=capture)
        status = "software_only" if software.status in ("ok", "partial") else "unavailable"
        return PerfProbe(status, probe.status, executable, probe, software)
    if probe.status in ("launch_error", "timeout", "wait_error", "probe_failed"):
        return PerfProbe("unavailable", probe.status, executable, probe)
    # One PMU can be unsupported while software events remain available.
    return PerfProbe("ready", executable=executable, control=probe)


def measure(argv, *, cwd=None, env=None, timeout_s=30.0, expected_status=0,
            expected_stdout=None, probe=None, groups=GROUPS, capture=_capture) -> Measurement:
    """Measure an argv with separate timed and optional counter passes.

    Compare status and full output of instrumented passes to the timed
    invocation. `expected_stdout` optionally asserts an independent result;
    verification by the calling benchmark remains the caller's contract.
    """
    argv = tuple(argv)
    env = _environment(env)
    timed = capture(argv, cwd=cwd, env=env, timeout_s=timeout_s, rss=True)
    if timed.status_reason or timed.status != expected_status or (
        expected_stdout is not None and timed.stdout != expected_stdout
    ):
        return Measurement(timed, PerfProbe("unavailable", "workload_not_verified"), ())
    if probe is None:
        probe = probe_perf(cwd=cwd, env=env, timeout_s=min(timeout_s, 3.0), capture=capture)
    passes = ()
    if probe.status in ("ready", "software_only") and probe.executable:
        passes = tuple(
            _perf_pass(probe.executable, group, argv, cwd=cwd, env=env,
                       timeout_s=timeout_s, reference=timed, capture=capture)
            if probe.status == "ready" or group == GROUPS[-1]
            else _unavailable(group, "permission_denied")
            for group in groups
        )
    elif probe.reason:
        passes = tuple(_unavailable(group, probe.reason) for group in groups)
    return Measurement(timed, probe, passes)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--timeout", type=float, default=30.0)
    parser.add_argument("--expected-status", type=int, default=0)
    parser.add_argument("--probe", action="store_true", help="run the controlled perf probe only")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if not math.isfinite(args.timeout) or args.timeout <= 0:
        parser.error("timeout must be positive and finite")
    if args.probe:
        if args.command:
            parser.error("--probe takes no workload command")
        print(json.dumps(asdict(probe_perf(timeout_s=args.timeout)), indent=2))
        return 0
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not command:
        parser.error("a workload command is required after --")
    report = measure(command, timeout_s=args.timeout, expected_status=args.expected_status)
    print(json.dumps(report.to_record(), indent=2))
    return int(report.execution.status_reason is not None or
               report.execution.status != args.expected_status)


if __name__ == "__main__":
    sys.exit(main())
