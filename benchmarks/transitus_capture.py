"""Isolation for exact Transitus performance gates and Linux child RSS."""
from contextlib import contextmanager
from functools import lru_cache
import os
from pathlib import Path
import re
from statistics import median
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory

from common import sha256
from ferrum.protocol import regression_readout, summarize

MIN_QUALIFICATION_PAIRS = 100
MIN_QUALIFICATION_WARMUPS = 5
MIN_QUALIFICATION_SESSIONS = 2
RATIO_LIMIT = (110, 100)
LINUX_RSS = "linux-native-wait4-ru_maxrss-kib-v1"
GNU_RSS = "linux-gnu-time-wait4-ru_maxrss-kib-v1"
NATIVE_FLAGS = ("-std=c11", "-O2", "-Wall", "-Wextra", "-Werror")
_rss_executable_storage = None
FERRUM_NOISE_BUDGET_PCT = 3.0
FERRUM_BOOTSTRAPS = 4000
FERRUM_SEED = 4567


def native_wait4(executable, argv, *, env, timeout, input, method=LINUX_RSS):
    """Read an isolated native helper's direct wait4 child, not this runner.

    Python's own POSIX spawn + wait4 is deliberately not a provider: Linux
    can credit its child with this potentially large collector's pre-exec RSS.
    """
    with TemporaryDirectory(prefix="transitus-rss-") as scratch:
        metric = Path(scratch) / "rss"
        launcher = [str(executable), str(metric)]
        if method == GNU_RSS:
            launcher = [str(executable), "-q", "-f", "%M", "-o", str(metric), "--"]
        argv = launcher + list(map(os.fspath, argv))
        process = subprocess.Popen(argv, env=env, start_new_session=True, stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            stdout, stderr = process.communicate(input, timeout=timeout)
        except BaseException:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                process.wait(timeout=1)
            except subprocess.TimeoutExpired:
                pass
            raise
        finally:
            # Never wait for inherited pipe EOF after timeout; an escaped
            # descendant can hold one open. This is measurement, not a sandbox.
            for pipe in (process.stdin, process.stdout, process.stderr):
                pipe.close()
        try:
            raw = metric.read_bytes()
        except FileNotFoundError as error:
            raise ValueError("native wait4 provider produced no child RSS") from error
        if not re.fullmatch(rb"[0-9]+\n", raw):
            raise ValueError("invalid native wait4 per-child RSS record")
        return subprocess.CompletedProcess(argv, process.returncode, stdout, stderr), int(raw) * 1024


def calibrate_rss(provider, env):
    sentinel = Path("/usr/bin/true")
    if not sentinel.is_file():
        return None
    peaks = []
    for _ in range(3):
        proc, value = native_wait4(provider["path"], [sentinel], env=env, timeout=5, input=b"",
                                   method=provider["method"])
        if proc.returncode or proc.stdout or proc.stderr:
            return None
        peaks.append(value)
    return {**provider, "sentinel": str(sentinel), "sentinel_sha256": sha256(sentinel),
            "floor_samples_bytes": peaks, "floor_bytes": max(peaks)}


@lru_cache(maxsize=1)
def rss_provider():
    global _rss_executable_storage
    if not sys.platform.startswith("linux"):
        return None
    env = {"LC_ALL": "C", "PATH": "/usr/bin:/bin"}
    source = Path(__file__).with_name("transitus_wait4.c")
    cc = Path("/usr/bin/cc")
    if cc.is_file() and source.is_file():
        try:
            storage = TemporaryDirectory(prefix="transitus-wait4-")
            helper = Path(storage.name) / "wait4"
            compiler = subprocess.run([cc, "--version"], env=env, timeout=5, capture_output=True)
            result = subprocess.run([cc, *NATIVE_FLAGS, source, "-o", helper],
                                    env=env, timeout=20, capture_output=True)
            if compiler.returncode == 0 and result.returncode == 0:
                provider = calibrate_rss({
                    "method": LINUX_RSS, "path": str(helper), "sha256": sha256(helper),
                    "source_sha256": sha256(source), "compiler": str(cc.resolve()),
                    "compiler_sha256": sha256(cc), "compiler_version": compiler.stdout.decode("ascii").splitlines()[0],
                    "compiler_flags": NATIVE_FLAGS,
                }, env)
                if provider is not None:
                    _rss_executable_storage = storage  # Keep the runner's file alive.
                    return provider
        except (OSError, ValueError, IndexError, subprocess.SubprocessError):
            pass
    tool = Path("/usr/bin/time")
    if tool.is_file():
        try:
            identity = subprocess.run([tool, "--version"], env=env, timeout=5, capture_output=True)
            first = identity.stdout.decode("ascii").splitlines()
            if not identity.returncode and first and first[0].startswith("time (GNU Time)"):
                return calibrate_rss({"method": GNU_RSS, "path": str(tool), "version": first[0],
                                      "sha256": sha256(tool)}, env)
        except (OSError, ValueError, subprocess.SubprocessError):
            pass
    return None


def linux_child_rss(argv, *, env, timeout, input):
    provider = rss_provider()
    if provider is None:
        raise ValueError("no qualified native wait4 per-child RSS provider on this platform")
    return native_wait4(provider["path"], argv, env=env, timeout=timeout, input=input, method=provider["method"])


@contextmanager
def cpu_affinity(cpu):
    if cpu is None:
        yield
        return
    if not hasattr(os, "sched_getaffinity") or not hasattr(os, "sched_setaffinity"):
        raise ValueError("this platform cannot verify runner CPU affinity")
    original = os.sched_getaffinity(0)
    if cpu not in original:
        raise ValueError("requested CPU is not available to the runner")
    os.sched_setaffinity(0, {cpu})
    try:
        if os.sched_getaffinity(0) != {cpu}:
            raise ValueError("requested CPU affinity was not applied")
        yield
    finally:
        os.sched_setaffinity(0, original)


def pair_columns(pairs, key, requested, minimum, *, arms=("hir", "vm")):
    if len(pairs) != requested:
        raise ValueError("missing complete timed pairs")
    if len(pairs) < minimum:
        raise ValueError(f"requires at least {minimum} complete pairs")
    cols = [[], []]
    for index, pair in enumerate(pairs, start=1):
        order = pair.get("order")
        if (pair.get("pair") != index or order not in (list(arms), list(reversed(arms)))
                or index > 1 and order != list(reversed(pairs[index - 2]["order"]))):
            raise ValueError("pairs must have complete adjacent alternating orders")
        for j, arm in enumerate(arms):
            try:
                value = pair[arm][key]
            except (KeyError, TypeError) as error:
                raise ValueError(f"missing paired clock/metric {key}") from error
            if type(value) is not int or value <= 0:
                raise ValueError(f"paired clock/metric {key} must be a positive integer")
            cols[j].append(value)
    return cols


def median_twice(values):
    ordered = sorted(values)
    n = len(ordered)
    return ordered[(n - 1) // 2] + ordered[n // 2]


def median_ratio_gate(key, pairs, requested, *, minimum=MIN_QUALIFICATION_PAIRS, reason=None):
    """Apply the threshold to the medians of the arms, not paired quotients."""
    gate = {
        "clock_or_metric": key, "statistic": "VM median divided by HIR median",
        "limit_ratio": 1.10, "limit_exact_fraction": RATIO_LIMIT,
        "minimum_pairs": minimum, "requested_pairs": requested, "observed_pairs": len(pairs),
        "status": "unqualified",
    }
    try:
        if reason is not None:
            raise ValueError(reason)
        left, right = pair_columns(pairs, key, requested, minimum)
    except ValueError as error:
        return {**gate, "reason": str(error)}
    h2, v2 = median_twice(left), median_twice(right)
    n, d = RATIO_LIMIT
    return {
        **gate, "hir_median": h2 / 2, "vm_median": v2 / 2,
        "vm_hir_ratio_of_medians": v2 / h2,
        "descriptive_median_of_paired_vm_hir_quotients": median(v / h for h, v in zip(left, right)),
        "status": "pass" if v2 * d <= h2 * n else "fail",
    }


def ferrum_pairs(pairs, key, requested, minimum, *, arms=("hir", "vm")):
    a, b = pair_columns(pairs, key, requested, minimum, arms=arms)
    return [{"order": "AB" if pair["order"][0] == arms[0] else "BA", "a_ns": left, "b_ns": right}
            for pair, left, right in zip(pairs, a, b)]


def aa_gate(pairs, key, requested, *, minimum=MIN_QUALIFICATION_PAIRS, reason=None,
            ab_pairs=None, noise_budget_pct=FERRUM_NOISE_BUDGET_PCT):
    """Order-stratified Ferrum bootstraps with predeclared same-binary p90 noise."""
    gate = {"measurement": key, "backend_for_both_arms": "hir",
            "requested_pairs": requested, "minimum_pairs": minimum,
            "observed_pairs": len(pairs), "status": "unqualified",
            "noise_budget_pct": noise_budget_pct, "bootstrap_resamples": FERRUM_BOOTSTRAPS,
            "bootstrap_seed": FERRUM_SEED}
    try:
        if reason is not None:
            raise ValueError(reason)
        aa = summarize(ferrum_pairs(pairs, key, requested, minimum, arms=("a", "b")),
                       seed=FERRUM_SEED, resamples=FERRUM_BOOTSTRAPS)
    except ValueError as error:
        return {**gate, "reason": str(error)}
    ab = None
    if ab_pairs is not None:
        try:
            ab = summarize(ferrum_pairs(ab_pairs, key, requested, minimum), seed=FERRUM_SEED,
                           resamples=FERRUM_BOOTSTRAPS)
        except ValueError:
            pass  # The separate A/B gate records why it could not qualify.
    readout = regression_readout(aa, ab or aa, noise_budget_pct)
    return {**gate, "ferrum_aa": aa, "ferrum_ab": ab,
            "ferrum_effect_readout": readout if ab else None,
            "noise_floor_pct": readout["noise_floor_pct"],
            "reason": readout.get("reason"),
            "status": "fail" if readout["verdict"] == "inconclusive" else "pass"}
