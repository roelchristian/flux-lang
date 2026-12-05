#!/usr/bin/env python3
"""Collect attributable same-release HIR/VM observations; never authorize cutover."""

import argparse
from dataclasses import dataclass, replace
from contextlib import contextmanager
from hashlib import sha256 as hash_bytes
import json
import math
import os
from pathlib import Path
import re
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import perf_counter_ns, time_ns

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from harness.common import paired_samples, run_cli, sha256
from harness.protocol import (LIMITS, RESOURCE_KEYS, host_snapshot, profile_mismatches, read_build_receipt,
                             read_profile, runtime_environment, tool_output)
from numerical import workloads
from transitus import (BENCH, PHASES, REFERENCE_BOUNDARY, REFERENCE_ENV, REFERENCE_MODE,
                       REFERENCE_REFUSALS, Case, Witness, corpus_cases, golden, read_audit,
                       validate_audit_row)
from transitus_capture import (
    FERRUM_NOISE_BUDGET_PCT, MIN_QUALIFICATION_PAIRS, MIN_QUALIFICATION_SESSIONS, MIN_QUALIFICATION_WARMUPS,
    GNU_RSS, LINUX_RSS, aa_gate, cpu_affinity, linux_child_rss, median_ratio_gate, pair_columns, rss_provider,
)

SCHEMA = "flux-transitus-performance-v3"
BACKENDS = ("hir", "vm")
POLICIES = (0, 1)
UNTIMED = ("cli", "phases", "profile")
BOUNDARIES = {
    "parse_ns": "CLI file/module discovery and loading, lexing, parsing",
    "resolve_ns": "frontend resolution",
    "infer_ns": "frontend inference",
    "elaborate_ns": "typed HIR lowering and independent HIR admission",
    "eval_ns": "aggregate CLI execution including executable preparation, startup and output",
    "wall_ns": "whole phases subprocess, from spawn through captured output and process exit",
    "cli_wall_ns": "ordinary script subprocess, from spawn through captured output and process exit",
}
UNAVAILABLE = {
    "raw_process_startup_ns": "not instrumented independently of the whole subprocess",
    "runtime_initializer_ns": "not standalone; included in eval_ns and optional runtime_startup_ns",
    "steady_state_execution_ns": "not isolated from startup, effects or rendering",
}
# These keys come from the authoritative schema-2 emitter, not the
# historical expected reachability labels in corpus_cases(). A missing
# positive count still blocks this series. A generic counter is never
# renamed to imply more specialized scheduling than it actually records.
TRANSITUS_WITNESSES = {
    "closed-root": ("root_action_constructed", "root_action_forced"),
    "controller": ("direct_call", "tail_transfer"),
    "closures": ("closure_capture",),
    "fold": (),  # Exact seeded publication count below.
    "structure": ("dense_vm_native_dispatch",),
    "ordinary-suspension": ("nested_action_constructed", "nested_action_entered", "nested_action_returned"),
    "stream": ("stream_owned", "stream_published"),
    "reconciliation": ("root_action_forced",),
}
NUMERIC_WITNESSES = {
    "packed-expression": ("scalar",),
    "fused-comparison": ("scalar",),
    "packed-contraction": ("dense_vm_native_dispatch",),
    "deferred-order": ("query_owned", "query_published"),
}
CONTEXTUAL_TRAVERSAL = "contextual-traversal"
CONTEXTUAL_TRAVERSAL_COUNTS = {
    "sequence_traversal_owned": 6, "traversal_published": 6,
    "traversal_callback_entered": 8, "traversal_callback_returned": 8,
    "host_leaf_returned": 6,
}
REQUIRED_WORK_UNITS = {CONTEXTUAL_TRAVERSAL: 178}
COMPOSED = "composed-query-stream-fold-packed"
COMPOSED_COUNTS = {
    "query_owned": 1, "query_callback_entered": 1, "query_callback_returned": 1,
    "query_published": 1, "stream_owned": 1, "stream_callback_entered": 2,
    "stream_callback_returned": 2, "stream_published": 1, "seeded_fold_published": 1,
    "ready_packed_replayed": 0,
}
SEEDED_STAGE_UNAVAILABLE = ("individual seeded reducer prefix/element callback entries and returns",)
SPECIALIZED_UNAVAILABLE = {
    "fold": SEEDED_STAGE_UNAVAILABLE,
    COMPOSED: SEEDED_STAGE_UNAVAILABLE,
    "closures": ("generic structural-map callback dispatch",),
    "structure": ("individual shape obligation", "particular generic contraction"),
    "stream": ("window/scan stage-level demand",),
    "reconciliation": ("projected join, stable sort and grouping kernel dispatch",),
    "packed-expression": ("standalone packed-expression commitment",),
    "deferred-order": ("ordering-specific query callback scheduling",),
}


# Classify by authored input, not by observed timings or the number of
# operations a smoke fixture names. New cases must declare their class.
CASE_CLASSES = {
    "closed-root": "short",
    "controller": "short",
    "closures": "short",
    "fold": "short",
    "structure": "short",
    "ordinary-suspension": "short",
    "stream": "short",
    "reconciliation": "short",
    CONTEXTUAL_TRAVERSAL: "short",
    COMPOSED: "short",
    "packed-expression": "long",
    "fused-comparison": "long",
    "packed-contraction": "long",
    "deferred-order": "long",
}
MANIFEST_CASE_CLASSES = {
    "direct-scalar": "long", "tail-recursion": "long",
    "render-heavy": "long", "render-free": "short", "stream-returned-formal": "short",
}

LATENCY_RULES = {
    "short": {
        "route": "cli", "clock": "cli_wall_ns", "minimum_pairs": 30,
        "statistic": "median of adjacent paired VM minus HIR durations",
        "limit_ns": 2_000_000,
    },
    "long": {
        "route": "phases", "clock": "eval_ns", "minimum_pairs": 100,
        "statistic": "VM nearest-rank p95 divided by HIR nearest-rank p95",
        "rank": "ceil(95*n/100), one-based, separately per backend",
        "limit_ratio": 1.20, "limit_exact_fraction": (120, 100),
    },
}
DEFAULT_PAIRS = max(rule["minimum_pairs"] for rule in LATENCY_RULES.values())


class InterruptedSampling(Exception):
    def __init__(self, error, pairs, partial, stage, backend):
        super().__init__(str(error) or type(error).__name__)
        self.pairs = pairs
        self.partial = partial
        self.stage = stage
        self.backend = backend
        self.cancelled = isinstance(error, KeyboardInterrupt)


def latency_rule(case):
    kind = CASE_CLASSES.get(case.name) or MANIFEST_CASE_CLASSES.get(case.name)
    if kind is None:
        raise ValueError(f"no latency class declared for {case.name}")
    return {"workload_class": kind, **LATENCY_RULES[kind]}


def evaluate_latency(rule, pairs, requested_pairs, *, reason=None):
    verdict = {**rule, "requested_pairs": requested_pairs, "observed_pairs": len(pairs),
               "status": "unqualified"}
    if reason is not None:
        return {**verdict, "reason": reason}
    if len(pairs) != requested_pairs:
        return {**verdict, "reason": "missing complete timed pairs"}
    if len(pairs) < rule["minimum_pairs"]:
        return {**verdict, "reason": f"requires at least {rule['minimum_pairs']} complete timed pairs"}
    key = rule["clock"]
    try:
        hir = [pair["hir"][key] for pair in pairs]
        vm = [pair["vm"][key] for pair in pairs]
    except (KeyError, TypeError):
        return {**verdict, "reason": "missing timed clock"}
    if any(type(value) is not int or value <= 0 for value in (*hir, *vm)):
        return {**verdict, "reason": "timed clocks must be positive integer nanoseconds"}

    if rule["workload_class"] == "short":
        deltas = sorted(v - h for h, v in zip(hir, vm))
        count = len(deltas)
        # Compare the exact doubled median, not a rounded millisecond value.
        doubled = deltas[(count - 1) // 2] + deltas[count // 2]
        measurements = {"paired_median_vm_minus_hir_ns": doubled / 2}
        passes = doubled <= 2 * rule["limit_ns"]
    else:
        rank = (95 * len(hir) + 99) // 100
        h95, v95 = sorted(hir)[rank - 1], sorted(vm)[rank - 1]
        measurements = {"hir_p95_ns": h95, "vm_p95_ns": v95, "vm_hir_p95_ratio": v95 / h95}
        # Exactly compare 1.20, with no display rounding or float threshold.
        numerator, denominator = rule["limit_exact_fraction"]
        passes = v95 * denominator <= h95 * numerator
    return {**verdict, **measurements, "status": "pass" if passes else "fail"}


def corpus(scratch):
    for case in corpus_cases():
        if case.name in TRANSITUS_WITNESSES:
            yield replace(case, paths=TRANSITUS_WITNESSES[case.name])
    yield Case(
        CONTEXTUAL_TRAVERSAL,
        (str(BENCH.parent / "tests/fixtures/traversal/owned-contextual.flx"),),
        b"?1 []\n?1 [2 4]\n?0\nok []\nok [2 4]\nerr 44\n",
        paths=(), status=0,
    )
    # This witness is intentionally not omitted when older revisions fail the
    # composed query/stream/fold/packed route.
    yield Case(
        COMPOSED,
        (str(BENCH / "nucleus_ii" / "ready-in-query.flx"),),
        b"before\n[{id := 1}]\nafter\n",
        paths=("query_vm_native_dispatch", "stream_vm_native_dispatch"),
    )
    for case in workloads():
        if case.name in NUMERIC_WITNESSES:
            path = scratch / f"{case.name}.flx"
            path.write_bytes(case.source.encode("ascii"))
            # Each script checks its own numeric result via authored status.
            yield Case(case.name, (str(path),), case.stdout.encode("ascii"),
                       paths=NUMERIC_WITNESSES[case.name])


def merge_manifest_cases(scratch, fixtures):
    """Bind the C.01 controlled workload selections to declared fixture bytes."""
    path = BENCH / "qualification" / "transitus_c" / "manifest.json"
    if not path.is_file():
        return fixtures, None
    try:
        from transitus_c.fixtures import load_fixtures
    except ImportError as error:
        raise ValueError("C.01 fixture manifest loader is unavailable") from error

    merged = fixtures.copy()
    contents = path.read_bytes()
    supplied = load_fixtures(path)
    identity = json.loads(contents)
    if path.read_bytes() != contents or identity["release"] != "T.C.01":
        raise ValueError("C.01 manifest changed during fixture loading")
    if not MANIFEST_CASE_CLASSES.keys() <= supplied.keys():
        raise ValueError("incomplete T.C.01 controlled manifest workload set")
    for name, fixture in supplied.items():
        if name in fixtures:
            case = fixtures[name]
            if (Path(case.args[0]).read_bytes() != fixture.source
                    or case.stdout != fixture.stdout or case.status != fixture.status
                    or latency_rule(case)["workload_class"] != fixture.latency_class):
                raise ValueError(f"C.01 manifest disagrees with authored workload {name}")
            merged[name] = replace(case, paths=tuple(dict.fromkeys((*case.paths, *fixture.vm_paths))))
        else:
            if fixture.latency_class != MANIFEST_CASE_CLASSES.get(name):
                raise ValueError(f"unclassified or changed C.01 workload {name}")
            source = scratch / f"{name}.flx"
            source.write_bytes(fixture.source)
            merged[name] = Case(name, (str(source),), fixture.stdout, status=fixture.status,
                                paths=fixture.vm_paths)
    return merged, {"sha256": hash_bytes(contents).hexdigest(),
                    "path": "benchmarks/qualification/transitus_c/manifest.json", "programme_item": identity["release"],
                    "prerequisite_revision": identity["prerequisite_revision"], "workloads": list(supplied)}



def witness(case, policy):
    paths = case.paths
    exact = {}
    if case.name == "fold":
        # One six-element fold and one empty fold. Both publish through the
        # verified seeded instruction, not the older strict fold bridge.
        exact = {"seeded_fold_published": 2}
    elif case.name == "reconciliation":
        exact = {
            "inclusive_scan_owned": 1, "inclusive_scan_published": 1,
            "inclusive_scan_callback_entered": 6, "inclusive_scan_callback_returned": 6,
        }
    elif case.name == CONTEXTUAL_TRAVERSAL:
        exact = CONTEXTUAL_TRAVERSAL_COUNTS
    elif case.name == COMPOSED:
        exact = {**COMPOSED_COUNTS, "ready_packed_committed": policy}
    elif case.name == "packed-contraction" and policy == 1:
        # This event is backend-independent by itself; here it is a
        # positive witness only in a separately attested VM-only execution.
        paths += ("packed_matrix_completed",)
    return Witness(case.name, paths, tuple(exact.items()))


def startup_witness(case, policy):
    if case != "fused-comparison":
        return {}
    # One authored source array producer and one comparison initializer.
    return {"initializers_entered": 2, "initializers_returned": 2,
            "initializers_published": 2, "numeric_calls": 5,
            "packed_range_forms": policy, "ready_compare_attempted": policy,
            "ready_compare_committed": policy, "ready_compare_replayed": 0}


def witness_summary(contract, policy=0):
    return {
        "required_vm_paths": contract.positive,
        "exact_vm_counts": dict(contract.exact),
        "exact_vm_startup_counts": startup_witness(contract.name, policy),
        "unavailable_specialized_evidence": SPECIALIZED_UNAVAILABLE.get(contract.name, ()),
    }


def require_release(receipt_path, digest):
    receipt = read_build_receipt(receipt_path, digest)
    features = receipt.get("cargo_features")
    if (receipt["profile"] != "release" or not receipt["clean"] or not receipt["locked"]
            or not re.search(r"(?m)^release: 1\.85\.0$", receipt["rustc_vv"])):
        raise ValueError("a clean locked release build with pinned rustc 1.85.0 is required")
    if (type(features) is not list or not all(
            type(entry) is str and re.fullmatch(r"[A-Za-z0-9_.-]+", entry) for entry in features
    ) or len(features) != len(set(features)) or "backend-audit" not in features):
        raise ValueError("receipt must declare the exact Cargo feature set, including backend-audit")
    return receipt


def parse_phase(stderr):
    row = {}
    for line in stderr.splitlines():
        if not re.fullmatch(rb"[a-z_]+\t[0-9]+", line):
            raise ValueError(f"malformed phase row: {line[:150]!r}")
        name, value = line.split(b"\t")
        name = name.decode("ascii")
        if name not in PHASES or name in row:
            raise ValueError(f"unexpected or duplicate phase: {name}")
        row[name] = int(value)
    if row.keys() != set(PHASES) or any(value <= 0 for value in row.values()):
        raise ValueError("missing or nonpositive measured CLI phases")
    return row


PHASE_DETAIL_ENV = "FLUX_TRANSITUS_PHASE_DETAIL"
DETAIL_BOUNDARIES = {
    "executable_admission_ns": "VM lowering, verification, startup-view admission and root selection",
    "runtime_startup_ns": "runtime scopes, evaluator creation, callable installation and eager initializers",
    "root_execution_ns": "root construction/force and return, including rendering/I/O, excluding host finish",
}


DETAIL_V2_FIELDS = {
    "frontend_prepare_ns", "runtime_startup_ns", "root_execution_ns",
    "executable_lowering_ns", "executable_verification_ns", "executable_preparation_ns",
    "executable_lowering_attempts", "executable_verification_attempts",
    "executable_cache_hits", "executable_cache_misses",
    "startup_render_ns", "startup_host_io_ns", "root_render_ns", "root_host_io_ns",
    "runtime_settlement_ns", "runtime_other_ns",
}
DETAIL_V2_VM_FIELDS = {field for field in DETAIL_V2_FIELDS if field.startswith("executable_")}


def parse_attribution(stderr, backend, schema=1):
    if schema == 1:
        fields = {"runtime_startup_ns", "root_execution_ns"}
    elif schema == 2:
        fields = DETAIL_V2_FIELDS
    else:
        raise ValueError("unsupported requested runtime phase schema")
    required = {"runtime_phase_schema", *fields}
    if backend == "vm":
        required.add("executable_admission_ns")
    phases, details = [], {}
    for line in stderr.splitlines():
        label, _, value = line.partition(b"\t")
        name = label.decode("ascii")
        if name in PHASES:
            phases.append(line)
        elif name not in required or name in details or not re.fullmatch(rb"[0-9]+", value):
            raise ValueError(f"unexpected, malformed or duplicate attribution field: {name!r}")
        else:
            details[name] = int(value)
    base = parse_phase(b"\n".join(phases))
    if details.keys() != required or details["runtime_phase_schema"] != schema:
        raise ValueError("missing runtime phase attribution or unsupported version")
    admission = details.get("executable_admission_ns", 0)
    startup = details["runtime_startup_ns"]
    root = details["root_execution_ns"]
    if schema == 1:
        if admission + startup + root > base["eval_ns"]:
            raise ValueError("runtime phase attribution exceeds its eval_ns parent")
    else:
        if (admission + startup + root + details["runtime_settlement_ns"]
                + details["runtime_other_ns"] != base["eval_ns"]):
            raise ValueError("runtime phase v2 attribution does not reconcile with eval_ns")
        if sum(details[key] for key in ("executable_lowering_ns", "executable_verification_ns",
                                        "executable_preparation_ns")) != admission:
            raise ValueError("executable phases do not reconcile with admission")
        if backend == "hir" and any(details[key] for key in DETAIL_V2_VM_FIELDS):
            raise ValueError("HIR-only attribution cannot report executable activity")
        if (details["startup_render_ns"] + details["startup_host_io_ns"] > startup
                or details["root_render_ns"] + details["root_host_io_ns"] > root
                or sum(base[key] for key in PHASES if key != "eval_ns") > details["frontend_prepare_ns"]):
            raise ValueError("phase attribution subsets exceed their inclusive parent")
    return {**base, **details}


def profile_attribution(binary, case, backend, env, timeout, schema=1):
    # This auxiliary route never substitutes for the ordinary timing pairs.
    result = run_cli(*command(binary, backend, "phases", case.args),
                            env={**env, PHASE_DETAIL_ENV: str(schema)}, timeout=timeout,
                            input=case.stdin)
    expected_status = case.status if schema == 2 else 0
    if result.returncode != expected_status or result.stdout != case.stdout:
        raise ValueError(f"{backend} phase attribution did not execute the named workload")
    return parse_attribution(result.stderr, backend, schema)


def ownership(path, route, backend, contract, *, startup=None):
    strict = backend == "vm"
    proof = read_audit(
        path, route, (), strict=strict,
        witnesses=(contract,) if strict else (), include_records=True,
    )
    row, = proof["records"]
    return ownership_record(row, route, backend, contract, startup=startup)


def ownership_record(row, route, backend, contract, *, startup=None):
    strict = backend == "vm"
    validate_audit_row(row, route, contract, strict)
    if not strict:
        # A requested HIR run is a valid oracle only if it actually used HIR.
        if row["backend"] != "hir" or row.get(REFERENCE_MODE) != "observe":
            raise ValueError("explicit HIR must produce an observed HIR-only record")
        if (type(row.get(REFERENCE_BOUNDARY)) is not int or row[REFERENCE_BOUNDARY] <= 0
                or type(row.get(REFERENCE_REFUSALS)) is not int or row[REFERENCE_REFUSALS] != 0
                or any(row[key] != 0 for key in
                       ("image_entries", "vm_instructions", "hir_fallback_entries", "unsupported_entries"))):
            raise ValueError("explicit HIR has absent reference or mixed/refused evidence")
    elif startup:
        observed = row.get("startup")
        if not isinstance(observed, dict):
            raise ValueError("missing strict startup witness")
        for key, count in startup.items():
            if type(observed.get(key)) is not int or observed[key] != count:
                raise ValueError(f"expected exactly {count} startup.{key} witnesses")
    return row


def command(binary, backend, route, args):
    return [binary, "--backend", backend, *(() if route == "cli" else (route,)), *args]


def invoke(binary, case, backend, route, env, timeout, proof=None, contract=None):
    if proof is not None:
        if contract is None:
            raise ValueError("audit requires an explicit workload contract")
        if proof.exists() or proof.is_symlink():
            raise ValueError("refusing stale backend audit")
        env = {**env, "FLUX_BACKEND_AUDIT": str(proof),
               REFERENCE_ENV: "strict" if backend == "vm" else "observe"}
    before = perf_counter_ns()
    result = run_cli(*command(binary, backend, route, case.args), env=env, timeout=timeout,
                            input=case.stdin)
    wall = perf_counter_ns() - before
    if route == "cli":
        golden(case, result)
        if result.stderr:
            raise ValueError("profiling corpus must have no authored diagnostics")
        data = {"cli_wall_ns": wall}
    else:
        # The phases command discards an authored action's result status.
        # Ordinary and profile CLI probes independently check this status.
        status = 0 if route == "phases" else case.status
        if result.returncode != status or result.stdout != case.stdout:
            raise ValueError(f"{route} golden mismatch: exit {result.returncode}, "
                             f"stdout {result.stdout[:200]!r}, stderr {result.stderr[:400]!r}")
        if route == "phases":
            data = {"wall_ns": wall, **parse_phase(result.stderr)}
        else:
            data = read_profile(result.stderr)
            if "tracked_peak_bytes" not in data:
                raise ValueError("resource profile omitted tracked_peak_bytes")
    if proof is not None:
        return data, ownership(proof, route, backend, contract,
                               startup=startup_witness(case.name, int(env["FLUX_OPTIMIZE"])))
    return data


def samples(run_hir, run_vm, count, warmup, start_vm, *, arms=("hir", "vm")):
    # The common sampler owns alternation. This adapter retains qualification
    # chronology, including the successful first arm of an interrupted pair.
    runners = dict(zip(arms, (run_hir, run_vm)))
    labels = tuple(reversed(arms)) if start_vm else arms
    pairs = []
    for stage, runs in (("warmup", warmup), ("timing", count)):
        captured = pairs if stage == "timing" else []
        partial = None
        backend = None

        def probe(arm):
            def invoke():
                nonlocal backend, partial
                backend = arm
                if partial is None:
                    order = list(reversed(labels)) if len(captured) % 2 else list(labels)
                    partial = {"pair": len(captured) + 1, "order": order}
                return runners[arm]()
            return invoke

        def record(_index, arm_index, value):
            nonlocal partial
            partial[labels[arm_index]] = value
            if all(arm in partial for arm in arms):
                captured.append(partial)
                partial = None

        try:
            paired_samples([probe(arm) for arm in labels], runs, warmup=False, on_sample=record)
        except (OSError, ValueError, subprocess.SubprocessError, KeyboardInterrupt) as error:
            raise InterruptedSampling(error, pairs, partial if stage == "timing" else None,
                                      stage, backend) from error
    return pairs


def fixture_identity(case):
    source = Path(case.args[0])
    return {
        "source_sha256": sha256(source),
        "stdin_sha256": hash_bytes(case.stdin).hexdigest(),
        "expected_stdout_sha256": hash_bytes(case.stdout).hexdigest(),
        "expected_status": case.status,
    }


@dataclass(frozen=True)
class Performance:
    sessions: int
    phase_detail_v2: bool = False
    noise_budget_pct: float = FERRUM_NOISE_BUDGET_PCT
    cpu: int | None = None
    host_baseline: dict | None = None


@contextmanager
def session_host_controls(session, cpu, baseline=None):
    """Keep controls for a failed or interrupted session as well as a complete one."""
    session["host_before"] = host_snapshot(cpu)
    try:
        yield
    finally:
        session["host_after"] = host_snapshot(cpu)
        changed = [key for key in HOST_CONTROLS
                   if session["host_before"].get(key) != session["host_after"].get(key)
                   or baseline is not None and (
                       session["host_before"].get(key) != baseline.get(key)
                       or session["host_after"].get(key) != baseline.get(key))]
        session["gates"]["host_controls"] = {
            "status": "fail" if changed else "pass", "changed_controls": changed,
            "complete": True,
            "scope": "this workload, optimizer policy and session only",
        }


def capture_series(route, run_first, run_second, count, warmup, start_second, *, arms=("hir", "vm")):
    begin = time_ns()
    captured = {"route": route, "begin_utc_unix_ns": begin}
    try:
        pairs = samples(run_first, run_second, count, warmup, start_second, arms=arms)
    except InterruptedSampling as error:
        captured.update(status="incomplete", pairs=error.pairs, partial_pair=error.partial,
                        reason=f"{error.stage} {error.backend}: {error}", cancelled=error.cancelled)
    else:
        captured.update(status="complete", pairs=pairs)
    captured["end_utc_unix_ns"] = time_ns()
    return captured


def rss_observation(binary, case, backend, env, timeout):
    result, rss = linux_child_rss(command(binary, backend, "cli", case.args),
                                 env=env, timeout=timeout, input=case.stdin)
    golden(case, result)
    if result.stderr:
        raise ValueError("RSS corpus must have no authored diagnostics")
    return {"process_peak_rss_bytes": rss, "rss_above_launch_floor": rss > rss_provider()["floor_bytes"]}


def summarize_attribution(series):
    if series["status"] != "complete" or not series["pairs"]:
        return None
    output = {}
    for arm in BACKENDS:
        rows = [pair[arm] for pair in series["pairs"]]
        output[arm] = {}
        for key in sorted(set(rows[0]) - {"runtime_phase_schema"}):
            if not all(key in row for row in rows):
                continue
            values = sorted(row[key] for row in rows)
            output[arm][key] = {
                "median": median(values),
                "p95_nearest_rank": values[(95 * len(values) + 99) // 100 - 1],
            }
    return output


def capture_performance(binary, case, policy, count, warmup, timeout, env, rule, settings):
    sessions = []
    for index in range(settings.sessions):
        row = {"index": index + 1, "warmup_pairs_per_series": warmup, "series": {}, "gates": {}}
        sessions.append(row)
        with session_host_controls(row, settings.cpu, settings.host_baseline):
            captures = row["series"]
            gates = row["gates"]
            start = bool(policy) ^ bool(index % 2)
            def call(arm, route):
                return lambda: invoke(binary, case, arm, route, env, timeout)
            def capture(name, route, a, b, *, arms=("hir", "vm")):
                data = capture_series(route, a, b, count, warmup, start, arms=arms)
                captures[name] = data
                row["cancelled"] = bool(data.get("cancelled"))
                return data
            route = rule["route"]
            actual = capture("latency", route, call("hir", route), call("vm", route))
            gates["latency"] = evaluate_latency(rule, actual["pairs"], count, reason=actual.get("reason"))
            if row["cancelled"]:
                break
            actual = actual if route == "phases" else capture(
                "execution", "phases", call("hir", "phases"), call("vm", "phases"))
            row["execution_series"] = "latency" if route == "phases" else "execution"
            gates["execution_median"] = median_ratio_gate(
                "eval_ns", actual["pairs"], count, reason=actual.get("reason"))
            if row["cancelled"]:
                break
            if rss_provider():
                actual = capture("rss", "ordinary-cli-wait4",
                                 lambda: rss_observation(binary, case, "hir", env, timeout),
                                 lambda: rss_observation(binary, case, "vm", env, timeout))
                actual["provider"] = rss_provider()["method"]
                reason = actual.get("reason")
                if reason is None and any(
                        pair[arm].get("rss_above_launch_floor") is not True
                        for pair in actual["pairs"] for arm in BACKENDS):
                    reason = "RSS at or below the observed native launch floor"
                gates["process_rss"] = median_ratio_gate(
                    "process_peak_rss_bytes", actual["pairs"], count, reason=reason)
            else:
                gates["process_rss"] = median_ratio_gate(
                    "process_peak_rss_bytes", [], count, reason="no qualified per-child RSS provider")
            if row["cancelled"]:
                break
            aa_routes = [("aa_execution", "phases", "eval_ns")]
            if route == "cli":
                aa_routes.append(("aa_short_cli", "cli", "cli_wall_ns"))
            for name, aa_route, metric in aa_routes:
                actual = capture(name, aa_route, call("hir", aa_route), call("hir", aa_route), arms=("a", "b"))
                ab = captures[row["execution_series"]] if aa_route == "phases" else captures["latency"]
                gates[name] = aa_gate(actual["pairs"], metric, count, reason=actual.get("reason"),
                                      ab_pairs=ab["pairs"], noise_budget_pct=settings.noise_budget_pct)
                if row["cancelled"]:
                    break
            if row["cancelled"]:
                break
            if settings.phase_detail_v2:
                detail = lambda arm: lambda: profile_attribution(binary, case, arm, env, timeout, 2)
                actual = capture("phase_detail_v2", "phases-with-opt-in-schema-2", detail("hir"), detail("vm"))
                actual["detail_schema"] = 2
                actual["distribution"] = summarize_attribution(actual)
            if row["cancelled"]:
                break
    return sessions


def gate_across_sessions(sessions, key, expected):
    observations = [session["gates"][key] for session in sessions if key in session["gates"]]
    statuses = [value["status"] for value in observations]
    return {
        **(observations[0] if observations else {}), "first_session_view": 1,
        "status": "fail" if "fail" in statuses else (
            "pass" if len(statuses) == expected and all(status == "pass" for status in statuses)
            else "unqualified"),
        "complete": len(statuses) == expected and all(status in ("pass", "fail") for status in statuses),
        "sessions": observations,
    }



def series(binary, case, policy, proof_dir, count, warmup, timeout, check_only, *,
           phase_detail=False, performance=None):
    rule = latency_rule(case)
    # The ordinary CLI accepts script arguments after "--", but the
    # required phases probe does not. Compare only this common ingress.
    if case.route != "cli" or len(case.args) != 1:
        raise ValueError("performance cases must be ordinary CLI scripts with one file and no script arguments")
    identity = fixture_identity(case)
    if not set(case.env) <= LIMITS.keys():
        raise ValueError("case may only override recorded runtime limits")
    limits = {**LIMITS, **case.env}
    env = runtime_environment(policy, limits)
    contract = witness(case, policy)
    row = {
        "case": case.name, "optimize": policy, **identity, "bounds": limits,
        "audits": {}, "resource_profiles": {}, **witness_summary(contract, policy),
    }
    for backend in BACKENDS:
        row["audits"][backend] = {}
        for route in UNTIMED:
            file = proof_dir / f"{backend}-{route}.jsonl"
            try:
                data, audit = invoke(binary, case, backend, route, env, timeout, file, contract)
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                raise ValueError(f"{backend} {route}: {error}") from error
            row["audits"][backend][route] = audit
            if route == "profile":
                row["resource_profiles"][backend] = data
    changed = profile_mismatches(row["resource_profiles"]["hir"], row["resource_profiles"]["vm"],
                                 compare_work=True)
    if changed:
        raise ValueError(f"logical work or observable I/O differs: {changed}")
    expected_work = REQUIRED_WORK_UNITS.get(case.name)
    actual_work = row["resource_profiles"]["hir"]["work_units"]
    if expected_work is not None and actual_work != expected_work:
        raise ValueError(f"expected exactly {expected_work} authored work units, observed {actual_work}")
    if check_only:
        row["latency_gate"] = evaluate_latency(rule, [], 0, reason="timing not requested")
    elif performance is not None:
        sessions = capture_performance(binary, case, policy, count, warmup, timeout, env, rule, performance)
        row["sessions"] = sessions
        row["timing"] = sessions[0]["series"]["latency"]  # legacy first-series view
        first = sessions[0]
        if first["series"]["latency"]["status"] == "complete":
            observations = first["series"]["latency"]["pairs"]
            if observations:
                row["paired_median_vm_hir_ratio"] = {
                    key: median(pair["vm"][key] / pair["hir"][key] for pair in observations)
                    for key in observations[0]["hir"]
                    if all(type(pair[arm].get(key)) is int and pair[arm][key] > 0
                           for pair in observations for arm in BACKENDS)
                }
        for name in ("latency", "execution_median", "process_rss", "aa_execution", "aa_short_cli", "host_controls"):
            if name == "aa_short_cli" and rule["route"] != "cli":
                continue
            row[f"{name}_gate"] = gate_across_sessions(sessions, name, performance.sessions)
        if any(session.get("cancelled") for session in sessions):
            row["cancelled"] = True
    else:
        route = rule["route"]
        begin = time_ns()
        failure = None
        try:
            pair_rows = samples(
                lambda: invoke(binary, case, "hir", route, env, timeout),
                lambda: invoke(binary, case, "vm", route, env, timeout),
                count, warmup, start_vm=bool(policy),
            )
        except InterruptedSampling as error:
            failure = error
            pair_rows = error.pairs
        row["timing"] = {"route": route, "begin_utc_unix_ns": begin, "end_utc_unix_ns": time_ns(),
                         "pairs": pair_rows}
        if failure is not None:
            reason = f"{failure.stage} {failure.backend}: {failure}"
            row["timing"].update(status="incomplete", reason=reason, partial_pair=failure.partial)
            if failure.cancelled:
                row["cancelled"] = True
            row["latency_gate"] = evaluate_latency(rule, pair_rows, count, reason=reason)
        else:
            row["timing"]["status"] = "complete"
            keys = ("cli_wall_ns",) if route == "cli" else ("wall_ns", *PHASES)
            row["paired_median_vm_hir_ratio"] = {
                key: median(pair["vm"][key] / pair["hir"][key] for pair in pair_rows)
                for key in keys
                if all(type(pair[backend].get(key)) is int and pair[backend][key] > 0
                       for pair in pair_rows for backend in BACKENDS)
            } if pair_rows else {}
            row["latency_gate"] = evaluate_latency(rule, pair_rows, count)
    if phase_detail and not row.get("cancelled"):
        attributions, errors = {}, {}
        for backend in BACKENDS:
            try:
                attributions[backend] = profile_attribution(binary, case, backend, env, timeout)
            except KeyboardInterrupt:
                errors[backend] = "cancelled"
                row["cancelled"] = True
                break
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                errors[backend] = str(error)
        # Optional attribution cannot fill or discard actual timed samples.
        row["profile_attribution"] = attributions
        row["profile_attribution_status"] = "incomplete" if errors else "attributable"
        row["profile_attribution_errors"] = errors
    if fixture_identity(case) != identity:
        raise ValueError("fixture changed during attribution or sampling")
    return row


def identify_binary(binary, timeout):
    result = run_cli(binary, "--version",
                            timeout=min(timeout, 10), env=runtime_environment(1, LIMITS))
    version = result.stdout.decode("utf-8", errors="replace").strip()
    if result.returncode or not version or result.stderr:
        raise ValueError("could not identify the pinned executable in a clean environment")
    return version


HOST_CONTROLS = ("platform", "architecture", "cpu_model", "logical_cpu_count",
                 "runner_allowed_cpus", "requested_cpu", "cpu_governor",
                 "cpu_frequency_limits_khz", "cgroup_cpu_quota", "cgroup_memory_limit_bytes")


def prerequisite_relation(root, revision, parent, prerequisite):
    if not all(isinstance(commit, str) and re.fullmatch(r"[0-9a-f]{40}", commit)
               for commit in (revision, prerequisite)) or prerequisite == revision:
        return None
    resolved = tool_output(["git", "--no-replace-objects", "rev-parse", "--verify",
                            f"{prerequisite}^{{commit}}"], cwd=root)
    if resolved != prerequisite:
        return None
    if prerequisite == parent:
        return "first-parent"
    try:
        result = run_cli("git", "--no-replace-objects", "merge-base", "--is-ancestor", prerequisite, revision,
                         cwd=root, timeout=10)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return {0: "verified-ancestor", 1: "not-an-ancestor"}.get(result.returncode)


def collector_source(root, prerequisite, manifest_prerequisite=None):
    run = lambda *args: tool_output(["git", "--no-replace-objects", *args], cwd=root)
    lock = root / "Cargo.lock"
    revision, parent = run("rev-parse", "HEAD"), run("rev-parse", "HEAD^")
    branch = run("branch", "--show-current")
    baseline = prerequisite or manifest_prerequisite or parent
    return {
        "revision": revision,
        "tree": run("rev-parse", "HEAD^{tree}"),
        "branch": branch if branch else "detached" if branch == "" else None,
        "branch_attached": bool(branch),
        "first_parent": parent,
        "prerequisite": baseline,
        "prerequisite_origin": ("explicit" if prerequisite else "C.01 fixture manifest"
                                if manifest_prerequisite else "first-parent default"),
        "prerequisite_relationship": prerequisite_relation(root, revision, parent, baseline),
        "tracked_source_clean": run("status", "--porcelain", "--untracked-files=no") == "",
        "cargo_lock_sha256": sha256(lock) if lock.is_file() else None,
    }


def build_branch_provenance(source, build):
    actual = source["branch"]
    declared = build.get("branch")
    verified = actual if source.get("branch_attached", actual not in ("detached", None)) else None
    matches = verified is not None and declared in (verified, f"refs/heads/{verified}")
    return {"declared": declared, "verified": verified,
            "relationship": ("not-declared" if "branch" not in build
                             else "matches" if matches
                             else "unverified" if verified is None else "mismatch")}


def availability(phase_v2):
    unavailable = dict(UNAVAILABLE)
    if phase_v2 != "complete":
        condition = "not requested" if phase_v2 == "not-requested" else "incomplete across selected series"
        unavailable.update({
            "executable_lowering_verification_ns": f"paired schema-2 attribution {condition}",
            "render_ns": f"paired schema-2 startup/root rendering {condition}",
        })
    return unavailable


# These are cost questions, not extra clocks. In particular the root interval
# cannot be renamed kernel time or divided among callbacks without observation.
COST_BOUNDARIES = {
    "lowering": ("executable_lowering_ns", "independently timed executable lowering"),
    "verification": ("executable_verification_ns", "independently timed executable verification"),
    "startup": ("runtime_startup_ns", "inclusive runtime startup, callable installation and eager initialization"),
    "frame_construction": (None, "included in startup/root execution; no independent frame clock"),
    "operand_representation": (None, "included in root execution; no independent conversion/allocation clock"),
    "native_callback_preparation": (None, "included in startup/root execution; no independent callback preparation clock"),
    "kernel_execution": (None, "included in root execution; effects and rendering are not isolated kernel execution"),
    "result_publication": (None, "included in startup/root execution; rendering does not measure publication"),
}


def cost_decomposition(row):
    """Expose direct detail observations and explicit gaps, without subtraction."""
    sessions = row.get("sessions", ())
    breakdown = {}
    for name, (clock, scope) in COST_BOUNDARIES.items():
        if clock is None:
            breakdown[name] = {"status": "unavailable", "scope": scope}
            continue
        observations = []
        for index, session in enumerate(sessions, 1):
            detail = session.get("series", {}).get("phase_detail_v2", {})
            distribution = detail.get("distribution") or {}
            # An interrupted series may contain genuine earlier observations,
            # but does not supply a complete attribution distribution.
            if detail.get("status") == "complete" and all(
                    clock in distribution.get(arm, {}) for arm in BACKENDS):
                observations.append({"session": index, **{
                    arm: distribution[arm][clock] for arm in BACKENDS}})
        breakdown[name] = {
            "status": "measured" if sessions and len(observations) == len(sessions) else "unqualified",
            "clock": clock, "scope": scope, "sessions": observations,
            "clock_source": "separate opt-in schema-2 phase observations; not ordinary timing samples",
        }
    return breakdown


def reproduction(binary, case, policy):
    """Retain generated input bytes even when a refused path has no timing row."""
    return {
        **fixture_identity(case), "source_utf8": Path(case.args[0]).read_text(encoding="utf-8"),
        "stdin_hex": case.stdin.hex(), "limits": {**LIMITS, **case.env},
        "optimization_policy": policy,
        "argv_by_route": {backend: {route: list(map(os.fspath, command(binary, backend, route, case.args)))
                                     for route in UNTIMED} for backend in BACKENDS},
        "reference_audit_modes": {"hir": "observe", "vm": "strict"},
        "audit_capture": "set FLUX_BACKEND_AUDIT to a fresh sidecar for each untimed route",
    }


def selected_gate(rows, unrun, key):
    values = [row.get(key, {}).get("status") for row in rows]
    if "fail" in values:
        return "fail"
    if values and not unrun and not any(row.get("cancelled") for row in rows) and all(v == "pass" for v in values):
        return "pass"
    return "unqualified"


def complete_v2(row, sessions):
    reports = row.get("sessions", ())
    return len(reports) == sessions and all(
        session.get("series", {}).get("phase_detail_v2", {}).get("status") == "complete"
        for session in reports)


def qualification_result(report, args):
    if args.check_only:
        return {"status": "exploratory", "blockers": ["audit-only invocation; no performance samples"]}
    blockers = []
    if args.sessions < MIN_QUALIFICATION_SESSIONS:
        blockers.append("requires at least two independent fresh-process sessions")
    if args.warmup_pairs < MIN_QUALIFICATION_WARMUPS:
        blockers.append("requires at least five warmup pairs per series and session")
    if args.pairs < MIN_QUALIFICATION_PAIRS:
        blockers.append("requires at least 100 complete pairs per series and session")
    if not args.controlled_host or args.cpu is None:
        blockers.append("host must be explicitly attested as controlled and pinned to one CPU")
    manifest = report.get("fixture_manifest")
    if manifest is None:
        blockers.append("T.C.01 controlled fixture manifest is absent")
    if not args.phase_detail_v2:
        blockers.append("requires paired schema-2 phase attribution for every selected series and session")
    if args.cpu is not None and (
            report["host_before"].get("runner_allowed_cpus") != [args.cpu]
            or report["host_after"].get("runner_allowed_cpus") != [args.cpu]):
        blockers.append("observed CPU affinity does not match the pinned CPU")
    if any(report["host_before"].get(key) != report["host_after"].get(key) for key in HOST_CONTROLS):
        blockers.append("host controls changed between observations")
    provenance, build = report["source"], report["build"]
    if (not provenance["tracked_source_clean"] or provenance["revision"] != build["revision"]
            or provenance["cargo_lock_sha256"] != build["cargo_lock_sha256"]
            or not provenance["tree"]):
        blockers.append("collector source/lockfile does not attest the same clean build")
    if provenance["prerequisite_relationship"] not in ("first-parent", "verified-ancestor"):
        blockers.append("programme prerequisite is not a verified earlier Git ancestor")
    if manifest and (manifest["programme_item"] != report["programme_item"]
                     or manifest["prerequisite_revision"] != provenance["prerequisite"]):
        blockers.append("programme prerequisite does not match the T.C.01 fixture manifest")
    if (provenance["branch"] is None
            or report["build_branch"]["relationship"] not in ("matches", "not-declared")):
        blockers.append("declared build branch does not agree with verified checkout branch")
    complete = bool(report["rows"]) and not report["unrun_series"]
    noise = True
    session_controls = True
    for row in report["rows"]:
        complete &= row["status"] == "attributable" and not row.get("cancelled", False)
        for item in ("latency_gate", "execution_median_gate", "process_rss_gate", "aa_execution_gate"):
            complete &= row.get(item, {}).get("complete", False)
        noise &= row.get("aa_execution_gate", {}).get("status") == "pass"
        session_controls &= row.get("host_controls_gate", {}).get("status") == "pass"
        if report["latency_class_by_case"][row["case"]] == "short":
            complete &= row.get("aa_short_cli_gate", {}).get("complete", False)
            noise &= row.get("aa_short_cli_gate", {}).get("status") == "pass"
        if args.phase_detail:
            complete &= row.get("profile_attribution_status") == "attributable"
        if args.phase_detail_v2:
            complete &= complete_v2(row, args.sessions)
    if not complete:
        blockers.append("missing, invalid, interrupted or unaudited measurement series")
    if not noise:
        blockers.append("missing or noisy mirrored A/A controls")
    if not session_controls:
        blockers.append("missing or changed workload/session host controls")
    design_ready = (args.sessions >= MIN_QUALIFICATION_SESSIONS
                    and args.warmup_pairs >= MIN_QUALIFICATION_WARMUPS
                    and args.pairs >= MIN_QUALIFICATION_PAIRS)
    if not design_ready:
        return {"status": "exploratory", "blockers": blockers}
    if blockers:
        return {"status": "incomplete", "blockers": blockers}
    measures = ("selected_latency_status", "selected_execution_median_status", "selected_process_rss_status")
    if any(report[k] not in ("pass", "fail") for k in measures):
        return {"status": "incomplete", "blockers": ["missing verdict for a required measurement gate"]}
    return {"status": "red" if any(report[k] == "fail" for k in measures) else "pass",
            "blockers": []}


def validate_qualification_report(report, candidate_revision, candidate_binary_sha256):
    """Recompute the full controlled matrix from an archived v3 collector receipt.

    Summary verdicts, declared rules and selected-case filters are not authority.
    This validates supplied evidence; it does not independently execute or sign it.
    """
    def require(condition, reason):
        if not condition:
            raise ValueError(reason)

    def uint(value):
        return type(value) is int and value >= 0

    def digest(value, length=64):
        return isinstance(value, str) and re.fullmatch(f"[0-9a-f]{{{length}}}", value)

    try:
        require(digest(candidate_revision, 40) and digest(candidate_binary_sha256),
                "performance validation needs full candidate revision and binary SHA-256")
        require(type(report) is dict and report.get("schema") == SCHEMA,
                "expected flux-transitus-performance-v3 evidence")
        require(report.get("binary_sha256") == candidate_binary_sha256,
                "performance evidence uses a different candidate binary")
        source, build = report["source"], report["build"]
        require(source["revision"] == build["revision"] == candidate_revision,
                "performance source/build do not bind the exact candidate revision")
        require(build["schema"] == "flux-ferrum-build-v1"
                and build["binary_sha256"] == candidate_binary_sha256
                and build["profile"] == "release" and build["locked"] is True and build["clean"] is True
                and re.search(r"(?m)^release: 1\.85\.0$", build["rustc_vv"])
                and re.match(r"^cargo 1\.85\.0(?:\s|$)", build["cargo_version"])
                and isinstance(build["target"], str) and build["target"]
                and type(build["rustflags"]) is list and all(type(x) is str for x in build["rustflags"]),
                "performance build does not attest the pinned clean locked release")
        features = build["cargo_features"]
        require(type(features) is list and all(type(x) is str for x in features)
                and len(set(features)) == len(features) and "backend-audit" in features,
                "performance build is missing its exact audited Cargo feature set")
        require(source["tracked_source_clean"] is True and digest(source["tree"], 40)
                and source["cargo_lock_sha256"] == build["cargo_lock_sha256"]
                and build["cargo_lock_sha256"] == sha256(BENCH.parent / "Cargo.lock")
                and source["prerequisite_relationship"] in ("first-parent", "verified-ancestor"),
                "performance source, lockfile or prerequisite provenance is incomplete")
        git = ["git", "--no-replace-objects", "rev-parse", "--verify"]
        actual_tree = tool_output([*git, f"{candidate_revision}^{{tree}}"], cwd=BENCH.parent)
        actual_parent = tool_output([*git, f"{candidate_revision}^"], cwd=BENCH.parent)
        require(actual_tree == source["tree"] and source["first_parent"] == actual_parent
                and digest(actual_parent, 40),
                "performance candidate tree/parent does not match available Git objects")
        require(prerequisite_relation(BENCH.parent, candidate_revision, actual_parent, source["prerequisite"])
                == source["prerequisite_relationship"],
                "performance prerequisite ancestry does not match available Git objects")
        require(report["runner_sha256"] == sha256(Path(__file__))
                and report["runner_support_sha256"] == sha256(Path(__file__).with_name("transitus_capture.py"))
                and digest(report["build_receipt_sha256"]),
                "performance collector identity does not match this candidate's protocol")
        if "branch" in build:
            require(build_branch_provenance(source, build)["relationship"] == "matches",
                    "performance build branch does not match source provenance")

        count, warmup, sessions = (report[key] for key in
                                  ("pairs_per_series", "discarded_warmup_pairs", "sessions_per_series"))
        require(type(count) is int and MIN_QUALIFICATION_PAIRS <= count <= 1000 and count % 2 == 0
                and type(warmup) is int and MIN_QUALIFICATION_WARMUPS <= warmup <= 100
                and type(sessions) is int and MIN_QUALIFICATION_SESSIONS <= sessions <= 10,
                "performance session/pair/warmup floors are not satisfied")
        settings = report["capture_settings"]
        budget = settings["noise_budget_pct"]
        require(type(budget) in (int, float) and math.isfinite(budget)
                and 0 < budget <= FERRUM_NOISE_BUDGET_PCT,
                "performance noise budget exceeds the frozen 3% ceiling")
        require(list(settings["backends"]) == list(BACKENDS)
                and list(settings["optimization_policies"]) == list(POLICIES)
                and report["timing_requested"] is True and report["controlled_host_attested"] is True
                and report["paired_phase_detail_schema"] == 2 and report["bounds"] == LIMITS,
                "performance evidence is not a controlled paired dual-policy CLI measurement")
        baseline = report["host_before"]
        cpu = baseline["requested_cpu"]
        require(uint(cpu), "performance evidence is not pinned to one CPU")

        def host(snapshot):
            require(type(snapshot) is dict and set(HOST_CONTROLS) <= snapshot.keys()
                    and snapshot["runner_allowed_cpus"] == [cpu] and snapshot["requested_cpu"] == cpu
                    and all(snapshot[key] == baseline[key] for key in HOST_CONTROLS),
                    "host controls or CPU affinity differ from the run baseline")

        host(baseline)
        host(report["host_after"])
        provider = report["rss_provider"]
        require(type(provider) is dict and provider["method"] in (LINUX_RSS, GNU_RSS)
                and digest(provider["sha256"]) and digest(provider["sentinel_sha256"])
                and uint(provider["floor_bytes"])
                and type(provider["floor_samples_bytes"]) is list
                and len(provider["floor_samples_bytes"]) == 3
                and all(uint(x) for x in provider["floor_samples_bytes"])
                and provider["floor_bytes"] == max(provider["floor_samples_bytes"]),
                "missing validated independent per-child physical RSS provider")

        with TemporaryDirectory(prefix="flux-transitus-revalidate-") as directory:
            fixtures = {case.name: case for case in corpus(Path(directory))}
            fixtures, manifest = merge_manifest_cases(Path(directory), fixtures)
            require(report["fixture_manifest"] == manifest and manifest is not None
                    and manifest["prerequisite_revision"] == source["prerequisite"],
                    "performance fixture manifest/prerequisite does not match the frozen corpus")
            classes = {name: latency_rule(case)["workload_class"] for name, case in fixtures.items()}
            require(report["latency_class_by_case"] == classes
                    and report["omitted_cases"] == [] and report["unrun_series"] == [],
                    "performance evidence omits or reclassifies mandatory workloads")
            rows = report["rows"]
            require(type(rows) is list and len(rows) == len(fixtures) * len(POLICIES),
                    "performance evidence does not cover the complete workload/policy matrix")
            observed = set()
            previous_series_end = 0
            for row in rows:
                name, policy = row["case"], row["optimize"]
                require(name in fixtures and type(policy) is int and policy in POLICIES
                        and (name, policy) not in observed,
                        "performance evidence contains unknown, duplicate or invalid workload policies")
                observed.add((name, policy))
                case = fixtures[name]
                label = f"{name}/optimize={policy}"
                require(row["status"] == "attributable" and not row.get("cancelled")
                        and all(row.get(key) == value for key, value in fixture_identity(case).items())
                        and row["bounds"] == {**LIMITS, **case.env},
                        f"{label}: missing ownership, golden input/output identity or fixed limits")
                contract = witness(case, policy)
                for backend in BACKENDS:
                    require(set(row["audits"][backend]) == set(UNTIMED),
                            f"{label}: missing untimed ingress ownership proofs")
                    for route in UNTIMED:
                        ownership_record(row["audits"][backend][route], route, backend, contract,
                                         startup=startup_witness(name, policy))
                    profile = row["resource_profiles"][backend]
                    require(all(uint(profile[key]) for key in (*RESOURCE_KEYS, "tracked_peak_bytes")),
                            f"{label}: missing logical resource observations")
                require(not profile_mismatches(row["resource_profiles"]["hir"],
                                               row["resource_profiles"]["vm"], compare_work=True),
                        f"{label}: logical work or ordered I/O charges differ")
                if name in REQUIRED_WORK_UNITS:
                    require(row["resource_profiles"]["hir"]["work_units"] == REQUIRED_WORK_UNITS[name],
                            f"{label}: known authored logical work does not match")
                require(type(row["sessions"]) is list and len(row["sessions"]) == sessions,
                        f"{label}: missing independently warmed sessions")
                rule = latency_rule(case)
                for index, session in enumerate(row["sessions"], 1):
                    session_label = f"{label}/session={index}"
                    require(session["index"] == index and session["warmup_pairs_per_series"] == warmup
                            and not session.get("cancelled"), f"{session_label}: incomplete session")
                    host(session["host_before"])
                    host(session["host_after"])
                    data = session["series"]
                    start_second = bool(policy) ^ bool((index - 1) % 2)

                    def raw(series_name, route, key, *, arms=BACKENDS):
                        nonlocal previous_series_end
                        series_data = data[series_name]
                        require(series_data["route"] == route and series_data["status"] == "complete"
                                and not series_data.get("partial_pair") and not series_data.get("reason")
                                and not series_data.get("cancelled"),
                                f"{session_label}/{series_name}: incomplete or invalid raw samples")
                        begin, end = series_data["begin_utc_unix_ns"], series_data["end_utc_unix_ns"]
                        require(uint(begin) and uint(end) and previous_series_end <= begin < end,
                                f"{session_label}/{series_name}: overlapping or invalid observation intervals")
                        previous_series_end = end
                        pairs = series_data["pairs"]
                        require(type(pairs) is list, f"{session_label}: missing raw paired samples")
                        pair_columns(pairs, key, count, MIN_QUALIFICATION_PAIRS, arms=arms)
                        expected_first = list(reversed(arms)) if start_second else list(arms)
                        require(pairs[0]["order"] == expected_first,
                                f"{session_label}/{series_name}: incorrect policy/session starting order")
                        return pairs

                    latency = raw("latency", rule["route"], rule["clock"])
                    require(evaluate_latency(rule, latency, count)["status"] == "pass",
                            f"{session_label}: latency threshold failed")
                    execution_name = "latency" if rule["route"] == "phases" else "execution"
                    require(session["execution_series"] == execution_name,
                            f"{session_label}: execution clock uses the wrong ingress")
                    execution = latency if execution_name == "latency" else raw("execution", "phases", "eval_ns")
                    for pair in execution:
                        require(all(type(pair[arm][clock]) is int and pair[arm][clock] > 0
                                    for arm in BACKENDS for clock in ("wall_ns", *PHASES)),
                                f"{session_label}: missing uninstrumented phase clocks")
                    require(median_ratio_gate("eval_ns", execution, count)["status"] == "pass",
                            f"{session_label}: execution median exceeds 1.10x")
                    rss = raw("rss", "ordinary-cli-wait4", "process_peak_rss_bytes")
                    require(data["rss"]["provider"] == provider["method"]
                            and all(pair[arm]["process_peak_rss_bytes"] > provider["floor_bytes"]
                                    for pair in rss for arm in BACKENDS),
                            f"{session_label}: RSS samples do not exceed the independent launch floor")
                    require(median_ratio_gate("process_peak_rss_bytes", rss, count)["status"] == "pass",
                            f"{session_label}: physical peak RSS exceeds 1.10x")
                    controls = [("aa_execution", "phases", "eval_ns", execution)]
                    if rule["route"] == "cli":
                        controls.append(("aa_short_cli", "cli", "cli_wall_ns", latency))
                    for control_name, route, clock, comparison in controls:
                        control = raw(control_name, route, clock, arms=("a", "b"))
                        require(aa_gate(control, clock, count, ab_pairs=comparison,
                                        noise_budget_pct=budget)["status"] == "pass",
                                f"{session_label}/{control_name}: A/A control is missing or exceeds 3% noise")
                    detail = raw("phase_detail_v2", "phases-with-opt-in-schema-2", "eval_ns")
                    require(data["phase_detail_v2"]["detail_schema"] == 2,
                            f"{session_label}: missing versioned cost attribution")
                    for pair in detail:
                        for arm in BACKENDS:
                            fields = pair[arm]
                            require(type(fields) is dict and all(uint(x) for x in fields.values()),
                                    f"{session_label}: malformed direct cost observations")
                            encoded = "".join(f"{key}\t{value}\n" for key, value in fields.items()).encode("ascii")
                            parse_attribution(encoded, arm, 2)
            require(observed == {(name, policy) for name in fixtures for policy in POLICIES},
                    "performance workload/policy coverage is incomplete")
        return {"status": "pass", "cases": len(fixtures), "policies": list(POLICIES),
                "sessions_per_series": sessions, "pairs_per_series": count,
                "candidate_revision": candidate_revision, "binary_sha256": candidate_binary_sha256,
                "scope": "complete frozen CLI corpus; supplied observations revalidated"}
    except (KeyError, TypeError, IndexError, AttributeError, OverflowError, ZeroDivisionError) as error:
        raise ValueError(f"malformed performance qualification evidence: {error}") from error


def collect(args, parser):
    binary = args.binary.resolve(strict=True)
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise ValueError("binary is not an executable regular file")
    digest = sha256(binary)
    receipt_digest = sha256(args.build_receipt)
    build = require_release(args.build_receipt, digest)
    version = identify_binary(binary, args.timeout_s)
    runner = Path(__file__).resolve()
    root = runner.parents[2]
    report = {
        "schema": SCHEMA, "programme_item": "T.C.01", "cutover_authorized": False,
        "build": build, "binary_sha256": digest, "binary_version": version,
        "build_receipt_sha256": receipt_digest, "runner_sha256": sha256(runner),
        "runner_support_sha256": sha256(runner.with_name("transitus_capture.py")),
        "host_before": host_snapshot(args.cpu), "controlled_host_attested": args.controlled_host,
        "capture_working_directory": str(Path.cwd()),
        "bounds": LIMITS, "phase_boundaries": BOUNDARIES,
        "timing_requested": not args.check_only, "latency_rules": LATENCY_RULES,
        "rss_provider": rss_provider() if not args.check_only else None,
        "profile_attribution_requested": args.phase_detail,
        "profile_attribution_boundaries": DETAIL_BOUNDARIES if args.phase_detail else None,
        "paired_phase_detail_schema": 2 if args.phase_detail_v2 else None,
        "session_independence": "serial fresh-child cohorts, separately warmed; not independent hosts",
        "capture_settings": {"backends": BACKENDS, "optimization_policies": POLICIES,
                             "timeout_s": args.timeout_s, "rss_route": "ordinary-cli",
                             "rss_process_scope": "direct child; job-control cleanup, not isolation",
                             "noise_budget_pct": args.noise_budget_pct,
                             "pair_order": "alternating; reversed by policy and session index"},
        "pairs_per_series": args.pairs if not args.check_only else 0,
        "discarded_warmup_pairs": args.warmup_pairs if not args.check_only else 0,
        "sessions_per_series": args.sessions if not args.check_only else 0, "rows": [],
    }
    settings = Performance(args.sessions, args.phase_detail_v2, args.noise_budget_pct, args.cpu,
                           report["host_before"])
    with TemporaryDirectory(prefix="flux-transitus-performance-") as temporary:
        scratch = Path(temporary)
        fixtures = {case.name: case for case in corpus(scratch)}
        if fixtures.keys() != CASE_CLASSES.keys():
            raise ValueError("latency classifications do not exactly cover the authored corpus")
        fixtures, manifest = merge_manifest_cases(scratch, fixtures)
        report["fixture_manifest"] = manifest
        manifest_prerequisite = manifest["prerequisite_revision"] if manifest else None
        provenance = collector_source(root, args.prerequisite, manifest_prerequisite)
        report["source"] = provenance
        report["build_branch"] = build_branch_provenance(provenance, build)
        report["latency_class_by_case"] = {name: latency_rule(case)["workload_class"]
                                           for name, case in fixtures.items()}
        if set(args.case) - fixtures.keys():
            parser.error(f"unknown cases: {', '.join(sorted(set(args.case) - fixtures.keys()))}")
        selected = [case for name, case in fixtures.items() if not args.case or name in args.case]
        report["omitted_cases"] = sorted(set(fixtures) - {case.name for case in selected})
        requested = [(case, policy) for case in selected for policy in POLICIES]
        for i, (case, policy) in enumerate(requested):
            proof_dir = scratch / f"audit-{i}-{policy}"
            proof_dir.mkdir()
            case_reproduction = reproduction(binary, case, policy)
            try:
                row = series(binary, case, policy, proof_dir, args.pairs, args.warmup_pairs,
                             args.timeout_s, args.check_only, phase_detail=args.phase_detail,
                             performance=settings)
            except (OSError, ValueError, subprocess.SubprocessError, KeyboardInterrupt) as error:
                reason = str(error) or type(error).__name__
                rule = latency_rule(case)
                row = {
                    "case": case.name, "optimize": policy, "status": "incomplete",
                    "reason": reason, **witness_summary(witness(case, policy), policy),
                    "latency_gate": evaluate_latency(rule, [], 0 if args.check_only else args.pairs, reason=reason),
                }
                if "VM backend cannot own " in reason:
                    row["disposition"] = "unsupported; return to Programme B"
                if isinstance(error, KeyboardInterrupt):
                    row["cancelled"] = True
            else:
                row["status"] = "attributable"
            row["reproduction"] = case_reproduction
            row["cost_decomposition"] = cost_decomposition(row)
            report["rows"].append(row)
            if row.get("cancelled"):
                break
        report["unrun_series"] = [{"case": case.name, "optimize": policy}
                                  for case, policy in requested[len(report["rows"]):]]
    provider = report["rss_provider"]
    if provider and (sha256(Path(provider["path"])) != provider["sha256"]
                     or sha256(Path(provider["sentinel"])) != provider["sentinel_sha256"]):
        raise ValueError("native RSS helper or its launch-floor sentinel changed")
    if manifest and sha256(root / manifest["path"]) != manifest["sha256"]:
        raise ValueError("C.01 fixture manifest changed during collection")
    if (sha256(binary) != digest or sha256(args.build_receipt) != receipt_digest
            or collector_source(root, args.prerequisite, manifest_prerequisite) != provenance
            or sha256(runner) != report["runner_sha256"]
            or sha256(runner.with_name("transitus_capture.py")) != report["runner_support_sha256"]):
        raise ValueError("binary, build receipt, collector or source changed; discarding all observations")
    report["host_after"] = host_snapshot(args.cpu)
    rows, unrun = report["rows"], report["unrun_series"]
    complete = bool(rows) and not unrun and all(
        row["status"] == "attributable"
        and not row.get("cancelled")
        and (not args.phase_detail or row.get("profile_attribution_status") == "attributable")
        for row in rows
    )
    for name in ("latency", "execution_median", "process_rss"):
        report[f"selected_{name}_status"] = ("unqualified" if args.check_only
                                             else selected_gate(rows, unrun, f"{name}_gate"))
    phase_v2 = ("not-requested" if not args.phase_detail_v2 else "complete" if rows and not unrun
                and all(complete_v2(row, args.sessions) for row in rows) else "incomplete")
    report["paired_phase_detail_status"] = phase_v2
    report["unavailable"] = availability(phase_v2)
    report["qualification"] = {**qualification_result(report, args),
                               "scope": "selected cases only" if report["omitted_cases"] else "whole corpus"}
    # Exit zero is a genuinely auditable/qualified result, except the
    # explicit evidence-only check, which cannot qualify performance.
    verdict = report["qualification"]["status"]
    if not complete or (not args.check_only and verdict not in ("pass", "red")):
        report["status"] = "incomplete"
    elif verdict == "red":
        report["status"] = ("latency-threshold-exceeded" if report["selected_latency_status"] == "fail"
                            else "performance-threshold-exceeded")
    else:
        report["status"] = "attributable"
    rendered = json.dumps(report, indent=2, allow_nan=False) + "\n"
    if args.output:
        with args.output.open("x", encoding="utf-8") as file:
            file.write(rendered)
    else:
        sys.stdout.write(rendered)
    return 0 if report["status"] == "attributable" else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--build-receipt", type=Path, required=True)
    parser.add_argument("--case", action="append", default=[], help="exact workload name; default all")
    parser.add_argument("--pairs", type=int, default=DEFAULT_PAIRS,
                        help=f"timed pairs per workload and policy (default {DEFAULT_PAIRS})")
    parser.add_argument("--sessions", type=int, default=MIN_QUALIFICATION_SESSIONS)
    parser.add_argument("--warmup-pairs", type=int, default=MIN_QUALIFICATION_WARMUPS)
    parser.add_argument("--timeout-s", type=float, default=60)
    parser.add_argument("--noise-budget-pct", type=float, default=FERRUM_NOISE_BUDGET_PCT)
    parser.add_argument("--cpu", type=int, help="apply and attest one inherited child CPU affinity")
    parser.add_argument("--controlled-host", action="store_true",
                        help="attest dedicated/controlled host; still requires affinity and valid A/A evidence")
    parser.add_argument("--prerequisite", help="verified full programme prerequisite SHA (defaults to C.01 manifest baseline, then HEAD^)")
    parser.add_argument("--check-only", action="store_true", help="collect untimed evidence only")
    parser.add_argument("--phase-detail", action="store_true",
                        help="add a separate non-timing v1 startup/root observation per backend")
    parser.add_argument("--phase-detail-v2", action="store_true",
                        help="collect separate paired v2 attribution distributions (required for qualification)")
    parser.add_argument("--output", type=Path, help="write to a new file rather than stdout")
    args = parser.parse_args(argv)
    if not 2 <= args.pairs <= 1000 or args.pairs % 2 or not 0 <= args.warmup_pairs <= 100:
        parser.error("use an even 2–1000 pairs, and 0–100 warmup pairs")
    if not 1 <= args.sessions <= 10:
        parser.error("use 1–10 measurement sessions")
    if args.cpu is not None and args.cpu < 0:
        parser.error("CPU must be nonnegative")
    if args.prerequisite and not re.fullmatch(r"[0-9a-f]{40}", args.prerequisite):
        parser.error("prerequisite must be a full 40-digit Git SHA")
    if args.phase_detail_v2 and args.check_only:
        parser.error("paired v2 phase detail is not an audit-only operation")
    if not math.isfinite(args.timeout_s) or args.timeout_s <= 0:
        parser.error("timeout must be positive and finite")
    if not math.isfinite(args.noise_budget_pct) or not 0 < args.noise_budget_pct <= FERRUM_NOISE_BUDGET_PCT:
        parser.error(f"qualifying noise budget must be positive and at most {FERRUM_NOISE_BUDGET_PCT}%")
    if args.output and (args.output.exists() or args.output.is_symlink()):
        parser.error("refusing an existing output path")
    try:
        with cpu_affinity(args.cpu):
            return collect(args, parser)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"transitus performance: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
