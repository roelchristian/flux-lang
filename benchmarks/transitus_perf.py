#!/usr/bin/env python3
"""Collect attributable same-release HIR/VM observations; never authorize cutover."""

import argparse
from dataclasses import replace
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

from common import sha256
from ferrum.protocol import (LIMITS, host_snapshot, profile_mismatches, read_build_receipt,
                             read_profile, runtime_environment)
from nucleus import workloads
from transitus import (BENCH, PHASES, REFERENCE_BOUNDARY, REFERENCE_ENV, REFERENCE_MODE,
                       REFERENCE_REFUSALS, Case, Witness, corpus_cases, golden, read_audit)

SCHEMA = "flux-transitus-performance-v2"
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
    "executable_lowering_verification_ns": "not standalone; included in eval_ns and optional executable_admission_ns",
    "runtime_initializer_ns": "not standalone; included in eval_ns and optional runtime_startup_ns",
    "steady_state_execution_ns": "not isolated from startup, effects or rendering",
    "render_ns": "included in eval_ns",
    "process_peak_rss_bytes": "portable report lacks a qualified per-child physical-memory source",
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
    "fused-comparison": ("standalone fused-comparison commitment",),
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
    if case.name not in CASE_CLASSES:
        raise ValueError(f"no latency class declared for {case.name}")
    kind = CASE_CLASSES[case.name]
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
        (str(BENCH / "traversatio_v" / "owned-contextual.flx"),),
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


def witness(case, policy):
    paths = case.paths
    exact = {}
    if case.name == "fold":
        # One six-element fold and one empty fold. Both publish through the
        # verified seeded instruction, not the older strict fold bridge.
        exact = {"seeded_fold_published": 2}
    elif case.name == CONTEXTUAL_TRAVERSAL:
        exact = CONTEXTUAL_TRAVERSAL_COUNTS
    elif case.name == COMPOSED:
        exact = {**COMPOSED_COUNTS, "ready_packed_committed": policy}
    elif case.name == "packed-contraction" and policy == 1:
        # This event is backend-independent by itself; here it is a
        # positive witness only in a separately attested VM-only execution.
        paths += ("packed_matrix_completed",)
    return Witness(case.name, paths, tuple(exact.items()))


def witness_summary(contract):
    return {
        "required_vm_paths": contract.positive,
        "exact_vm_counts": dict(contract.exact),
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


def parse_attribution(stderr, backend):
    required = {"runtime_phase_schema", "runtime_startup_ns", "root_execution_ns"}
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
    if details.keys() != required or details["runtime_phase_schema"] != 1:
        raise ValueError("missing runtime phase attribution or unsupported version")
    if sum(value for name, value in details.items() if name != "runtime_phase_schema") > base["eval_ns"]:
        raise ValueError("runtime phase attribution exceeds its eval_ns parent")
    return {**base, **details}


def profile_attribution(binary, case, backend, env, timeout):
    # This auxiliary run is not audited or timed and cannot supply a pair.
    result = subprocess.run(command(binary, backend, "phases", case.args),
                            env={**env, PHASE_DETAIL_ENV: "1"}, timeout=timeout,
                            input=case.stdin, capture_output=True)
    if result.returncode != 0 or result.stdout != case.stdout:
        raise ValueError(f"{backend} phase attribution did not execute the named workload")
    return parse_attribution(result.stderr, backend)


def ownership(path, route, backend, contract):
    strict = backend == "vm"
    proof = read_audit(
        path, route, (), strict=strict,
        witnesses=(contract,) if strict else (), include_records=True,
    )
    row, = proof["records"]
    if not strict:
        # A requested HIR run is a valid oracle only if it actually used HIR.
        if row["backend"] != "hir" or row.get(REFERENCE_MODE) != "observe":
            raise ValueError("explicit HIR must produce an observed HIR-only record")
        if (type(row.get(REFERENCE_BOUNDARY)) is not int or row[REFERENCE_BOUNDARY] <= 0
                or type(row.get(REFERENCE_REFUSALS)) is not int or row[REFERENCE_REFUSALS] != 0
                or any(row[key] != 0 for key in
                       ("image_entries", "vm_instructions", "hir_fallback_entries", "unsupported_entries"))):
            raise ValueError("explicit HIR has absent reference or mixed/refused evidence")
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
    result = subprocess.run(command(binary, backend, route, case.args), env=env, timeout=timeout,
                            input=case.stdin, capture_output=True)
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
        return data, ownership(proof, route, backend, contract)
    return data


def samples(run_hir, run_vm, count, warmup, start_vm):
    runners = {"hir": run_hir, "vm": run_vm}
    pairs = []
    for stage, runs in (("warmup", warmup), ("timing", count)):
        for index in range(runs):
            order = ["vm", "hir"] if start_vm ^ bool(index % 2) else ["hir", "vm"]
            pair = {"pair": index + 1, "order": order}
            for backend in order:
                try:
                    pair[backend] = runners[backend]()
                except (OSError, ValueError, subprocess.SubprocessError, KeyboardInterrupt) as error:
                    raise InterruptedSampling(error, pairs, pair if stage == "timing" else None,
                                              stage, backend) from error
            if stage == "timing":
                pairs.append(pair)
    return pairs


def fixture_identity(case):
    source = Path(case.args[0])
    return {
        "source_sha256": sha256(source),
        "stdin_sha256": hash_bytes(case.stdin).hexdigest(),
        "expected_stdout_sha256": hash_bytes(case.stdout).hexdigest(),
        "expected_status": case.status,
    }


def series(binary, case, policy, proof_dir, count, warmup, timeout, check_only, *, phase_detail=False):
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
        "audits": {}, "resource_profiles": {}, **witness_summary(contract),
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
    result = subprocess.run([binary, "--version"], capture_output=True,
                            timeout=min(timeout, 10), env=runtime_environment(1, LIMITS))
    version = result.stdout.decode("utf-8", errors="replace").strip()
    if result.returncode or not version or result.stderr:
        raise ValueError("could not identify the pinned executable in a clean environment")
    return version


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--build-receipt", type=Path, required=True)
    parser.add_argument("--case", action="append", default=[], help="exact workload name; default all")
    parser.add_argument("--pairs", type=int, default=DEFAULT_PAIRS,
                        help=f"timed pairs per workload and policy (default {DEFAULT_PAIRS})")
    parser.add_argument("--warmup-pairs", type=int, default=1)
    parser.add_argument("--timeout-s", type=float, default=60)
    parser.add_argument("--check-only", action="store_true", help="collect untimed evidence only")
    parser.add_argument("--phase-detail", action="store_true",
                        help="add a separate non-timing startup and root observation for each backend")
    parser.add_argument("--output", type=Path, help="write to a new file rather than stdout")
    args = parser.parse_args(argv)
    if not 2 <= args.pairs <= 1000 or args.pairs % 2 or not 0 <= args.warmup_pairs <= 100:
        parser.error("use an even 2–1000 pairs, and 0–100 warmup pairs")
    if not math.isfinite(args.timeout_s) or args.timeout_s <= 0:
        parser.error("timeout must be positive and finite")
    if args.output and (args.output.exists() or args.output.is_symlink()):
        parser.error("refusing an existing output path")

    try:
        binary = args.binary.resolve(strict=True)
        if not binary.is_file() or not os.access(binary, os.X_OK):
            raise ValueError("binary is not an executable regular file")
        digest = sha256(binary)
        receipt_digest = sha256(args.build_receipt)
        build = require_release(args.build_receipt, digest)
        version = identify_binary(binary, args.timeout_s)
        report = {
            "schema": SCHEMA, "cutover_authorized": False, "build": build, "binary_sha256": digest,
            "binary_version": version, "build_receipt_sha256": receipt_digest,
            "runner_sha256": sha256(Path(__file__).resolve()), "host_before": host_snapshot(None),
            "bounds": LIMITS, "phase_boundaries": BOUNDARIES, "unavailable": UNAVAILABLE,
            "timing_requested": not args.check_only,
            "latency_rules": LATENCY_RULES,
            "latency_class_by_case": CASE_CLASSES,
            "execution_median_gate": "not evaluated by this latency report; 1.10x remains a separate gate",
            "profile_attribution_requested": args.phase_detail,
            "profile_attribution_boundaries": DETAIL_BOUNDARIES if args.phase_detail else None,
            "pairs_per_series": args.pairs if not args.check_only else 0,
            "discarded_warmup_pairs": args.warmup_pairs if not args.check_only else 0,
            "rows": [],
        }
        with TemporaryDirectory(prefix="flux-transitus-performance-") as temporary:
            scratch = Path(temporary)
            fixtures = {case.name: case for case in corpus(scratch)}
            if set(args.case) - fixtures.keys():
                parser.error(f"unknown cases: {', '.join(sorted(set(args.case) - fixtures.keys()))}")
            if fixtures.keys() != CASE_CLASSES.keys():
                raise ValueError("latency classifications do not exactly cover the authored corpus")
            selected = [case for name, case in fixtures.items() if not args.case or name in args.case]
            report["omitted_cases"] = sorted(set(fixtures) - {case.name for case in selected})
            requested = [(case, policy) for case in selected for policy in POLICIES]
            for i, (case, policy) in enumerate(requested):
                proof_dir = scratch / f"audit-{i}-{policy}"
                proof_dir.mkdir()
                try:
                    row = series(binary, case, policy, proof_dir, args.pairs, args.warmup_pairs,
                                 args.timeout_s, args.check_only, phase_detail=args.phase_detail)
                except (OSError, ValueError, subprocess.SubprocessError, KeyboardInterrupt) as error:
                    reason = str(error) or type(error).__name__
                    rule = latency_rule(case)
                    row = {
                        "case": case.name, "optimize": policy, "status": "incomplete",
                        "reason": reason, **witness_summary(witness(case, policy)),
                        "latency_gate": evaluate_latency(
                            rule, [], 0 if args.check_only else args.pairs, reason=reason
                        ),
                    }
                    if isinstance(error, KeyboardInterrupt):
                        row["cancelled"] = True
                else:
                    row["status"] = "attributable"
                report["rows"].append(row)
                if row.get("cancelled"):
                    break
            report["unrun_series"] = [{"case": case.name, "optimize": policy}
                                      for case, policy in requested[len(report["rows"]):]]
        if sha256(binary) != digest or sha256(args.build_receipt) != receipt_digest:
            raise ValueError("binary or build receipt changed; discarding all observations")
        report["host_after"] = host_snapshot(None)
        complete = bool(report["rows"]) and not report["unrun_series"] and all(
            row["status"] == "attributable"
            and not row.get("cancelled")
            and (not args.phase_detail or row.get("profile_attribution_status") == "attributable")
            for row in report["rows"]
        )
        verdicts = [row.get("latency_gate", {}).get("status") for row in report["rows"]]
        if args.check_only:
            latency = "unqualified"
        elif "fail" in verdicts:
            latency = "fail"
        elif (verdicts and not report["unrun_series"]
              and not any(row.get("cancelled") for row in report["rows"])
              and all(status == "pass" for status in verdicts)):
            latency = "pass"
        else:
            latency = "unqualified"
        report["selected_latency_status"] = latency
        missing_latency = not args.check_only and (
            not verdicts or any(status not in {"pass", "fail"} for status in verdicts)
        )
        if not complete or missing_latency:
            report["status"] = "incomplete"
        elif latency == "fail":
            report["status"] = "latency-threshold-exceeded"
        else:
            report["status"] = "attributable"
        rendered = json.dumps(report, indent=2, allow_nan=False) + "\n"
        if args.output:
            with args.output.open("x", encoding="utf-8") as file:
                file.write(rendered)
        else:
            sys.stdout.write(rendered)
        return 0 if report["status"] == "attributable" else 1
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"transitus performance: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
