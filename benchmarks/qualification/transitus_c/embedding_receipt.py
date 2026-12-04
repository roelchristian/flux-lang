#!/usr/bin/env python3
"""Gather fixed-batch embedding evidence independently of CLI timing."""

import argparse
import json
import math
import re
from pathlib import Path
import sys
import subprocess
from statistics import median
from tempfile import TemporaryDirectory
from time import perf_counter_ns, time_ns

from fixtures import BASE_REVISION, MANIFEST, ROOT, digest, load_fixtures

from harness.common import paired_samples, run_cli
from harness.protocol import (LIMITS, host_snapshot, read_build_receipt, regression_readout,
                             runtime_environment, summarize, tool_output)
from transitus import (REFERENCE_BOUNDARY, REFERENCE_ENV, REFERENCE_MODE, Witness,
                       reject_constant, unique_pairs, validate_audit_row)

SCHEMA = "flux-transitus-c-embedding-v1"
RECEIPT = "flux-transitus-c-embedding-receipt-v1"
ROUTES = ("prepare", "reuse", "clone", "readmit")
UNQUALIFIED = "unqualified"
COUNTERS = ("retained_executable_plans", "executable_cache_hits", "executable_cache_misses",
            "executable_lowering_attempts", "executable_verification_attempts")
OBSERVATIONS = ("runtime_startup_ns", "root_execution_ns", "executable_lowering_ns",
                "executable_verification_ns")
FRONTEND = ("parse_ns", "prepare_ns", "resolve_ns", "infer_ns", "elaborate_ns")


def shared_rss():
    try:
        from transitus_capture import linux_child_rss, rss_provider
    except ModuleNotFoundError as error:
        if error.name != "transitus_capture":
            raise
        return None, None
    provider = rss_provider()
    if (not isinstance(provider, dict) or not provider.get("method")
            or not unsigned(provider.get("floor_bytes"))):
        return None, None
    return linux_child_rss, provider


def check_frontend(report):
    if not isinstance(report, dict) or not all(unsigned(report.get(key)) for key in FRONTEND):
        raise ValueError("missing frontend timing fields")
    if sum(report[key] for key in FRONTEND[2:]) > report["prepare_ns"]:
        raise ValueError("frontend child phases exceed their preparation interval")


def unsigned(x):
    return type(x) is int and x >= 0


def prove_detail(detail, *, backend, warm):
    if (not isinstance(detail, dict)
            or not all(unsigned(detail.get(k)) for k in (*COUNTERS, *OBSERVATIONS))):
        raise ValueError("incomplete embedding phase or cache observations")
    vm = backend == "vm"
    if (detail["retained_executable_plans"], detail["executable_cache_hits"],
         detail["executable_cache_misses"]) != (int(vm), int(vm and warm), int(vm and not warm)):
        raise ValueError("unexpected cache state for the measured route")
    if vm and not warm:
        if not (detail["executable_lowering_attempts"] and detail["executable_verification_attempts"]
                and unsigned(detail.get("executable_admission_ns"))):
            raise ValueError("cold VM call requires real lowering and verification observations")
    else:
        # A hit may still pay for checked ingress, not for fresh verification.
        if any(detail[k] for k in COUNTERS[3:] + OBSERVATIONS[2:]):
            raise ValueError("warm VM or HIR claimed new executable lowering or verification")
        if vm and not unsigned(detail.get("executable_admission_ns")):
            raise ValueError("missing warm VM admission observation")
        if not vm and detail.get("executable_admission_ns") is not None:
            raise ValueError("HIR should not report VM executable admission")


def check_probe(row, *, backend, policy, route, mode, count, fixture):
    if (not isinstance(row, dict)
            or (row.get("schema"), row.get("release"), row.get("backend"), row.get("optimize"),
                row.get("route"), row.get("mode"), row.get("batch_size"))
            != (SCHEMA, "T.C.01", backend, bool(policy), route, mode, count)
            or type(row["optimize"]) is not bool or type(row["batch_size"]) is not int):
        raise ValueError("wrong embedding probe identity")
    batch = row.get("batch")
    if not isinstance(batch, dict) or batch.get("graph_retained_across_calls") is not (route != "prepare"):
        raise ValueError("missing embedding retention observation")
    shape = batch.get("admitted_graph_shape")
    if not isinstance(shape, dict) or not all(
        unsigned(shape.get(k)) for k in ("expression_nodes", "definition_groups", "definitions", "constructors")
    ) or not shape["expression_nodes"]:
        raise ValueError("missing authenticated graph shape")
    if (route == "prepare") != (batch.get("initial_frontend") is None):
        raise ValueError("invalid batch initial frontend observation")
    if route != "prepare":
        check_frontend(batch["initial_frontend"])
    if (route in ("clone", "readmit")) != (batch.get("seed_execution_excluded") is not None):
        raise ValueError("clone/readmit must start from an actual observed donor")
    calls = batch.get("calls")
    if not isinstance(calls, list) or len(calls) != count:
        raise ValueError("incomplete embedding batch")
    if batch.get("seed_execution_excluded") is not None:
        check_call(batch["seed_execution_excluded"], backend, mode, fixture, warm=False)
    for index, call in enumerate(calls, 1):
        warm = route == "reuse" and index != 1
        expected = {
            "prepare": "cold_prepared",
            "reuse": "warm_prepared" if warm else "cold_prepared",
            "clone": "cold_clone",
            "readmit": "cold_readmission",
        }[route]
        if (not isinstance(call, dict) or type(call.get("call")) is not int
                or (call.get("call"), call.get("state")) != (index, expected)):
            raise ValueError("wrong embedding call order or cache state")
        if (route == "prepare") != (call.get("frontend") is not None):
            raise ValueError("wrong per-call preparation observation")
        if route == "prepare":
            check_frontend(call["frontend"])
        if (route == "clone") != unsigned(call.get("clone_ns")):
            raise ValueError("wrong per-call clone observation")
        if (route in ("clone", "readmit")) != unsigned(call.get("raw_hir_admission_ns")):
            raise ValueError("wrong per-call HIR readmission observation")
        check_call(call.get("execution"), backend, mode, fixture, warm)
    return row


def check_call(execution, backend, mode, fixture, warm):
    if (not isinstance(execution, dict)
            or not all(unsigned(execution.get(k)) for k in ("status", "checked_stdout_bytes", "eval_ns"))
            or (execution["status"], execution["checked_stdout_bytes"])
            != (fixture.status, len(fixture.stdout))):
        raise ValueError("embedding execution golden not verified")
    if mode == "detail":
        prove_detail(execution.get("detail"), backend=backend, warm=warm)
    elif execution.get("detail") is not None:
        raise ValueError("timed embedding run included internal observers")


def audits(path, fixture, backend, policy, count):
    if path.is_symlink() or not path.is_file():
        raise ValueError("missing independent embedding audit")
    with path.open("rb") as source:
        raw = source.read(4 * 1024 * 1024 + 1)
    if not raw.endswith(b"\n") or len(raw.splitlines()) != count or len(raw) > 4 * 1024 * 1024:
        raise ValueError("embedding audit has incomplete or extra executions")
    rows = [json.loads(line, object_pairs_hook=unique_pairs, parse_constant=reject_constant)
            for line in raw.splitlines()]
    for row in rows:
        strict = backend == "vm"
        _, actual = validate_audit_row(row, "embedding", Witness("call", fixture.vm_paths), strict)
        if actual != backend or (
            not strict and not (row.get(REFERENCE_MODE) == "observe"
                                and unsigned(row.get(REFERENCE_BOUNDARY))
                                and row[REFERENCE_BOUNDARY] > 0)
        ):
            raise ValueError("embedding audit did not witness the requested backend")
        if strict and fixture.name == "fused-comparison":
            startup = row.get("startup")
            expected = {"ready_compare_committed": policy, "ready_compare_replayed": 0,
                        "initializers_published": 2}
            if not isinstance(startup, dict) or any(
                not unsigned(startup.get(key)) or startup[key] != count
                for key, count in expected.items()
            ):
                raise ValueError("fused comparison has no exact startup commit/publication witness")
    return rows


def invoke(binary, cpu, timeout, fixture, paths, backend, policy, route, mode, count, *,
           audit=None, rss=None):
    environment = runtime_environment(policy, LIMITS)
    if audit is not None:
        environment.update({
            "FLUX_BACKEND_AUDIT": str(audit),
            REFERENCE_ENV: "strict" if backend == "vm" else "observe",
        })
    cmd = ([str(binary), backend, str(policy), route, mode, str(count),
            str(paths[0]), str(paths[1]), str(fixture.status)])
    if cpu is not None:
        cmd[:0] = ["taskset", "--cpu-list", str(cpu)]
    started = perf_counter_ns()
    try:
        if rss is None:
            result = run_cli(cmd[0], *cmd[1:], cwd=ROOT, env=environment,
                             timeout=timeout, stdin=subprocess.DEVNULL)
        else:
            capture, provider = rss
            result, peak = capture(cmd, env=environment, timeout=timeout, input=b"")
            if not unsigned(peak) or peak <= provider["floor_bytes"]:
                raise ValueError("embedding batch RSS is unavailable or at the launcher watermark")
    except subprocess.TimeoutExpired as err:
        raise RuntimeError(f"{fixture.name} {route} {backend}/{policy}: timed out") from err
    elapsed = perf_counter_ns() - started
    if result.returncode != 0 or result.stderr:
        raise RuntimeError(
            f"{fixture.name} {route} {backend}/{policy}: status={result.returncode}, "
            f"stderr={result.stderr[:480]!r}"
        )
    row = check_probe(json.loads(result.stdout, object_pairs_hook=unique_pairs, parse_constant=reject_constant),
                      backend=backend, policy=policy, route=route, mode=mode, count=count, fixture=fixture)
    if rss is not None:
        # Deliberately no wall or in-process timings in the RSS evidence.
        return {"batch_process_peak_rss_bytes": peak, "rss_method": provider["method"]}
    row["batch_process_wall_ns"] = elapsed
    return row


def series(sample, count, reverse, arms):
    pairs = []
    partial = None
    stage = None
    labels = tuple("BA" if reverse else "AB")

    def probe(arm):
        def invoke():
            nonlocal partial, stage
            stage = arm
            if partial is None:
                order = "".join(reversed(labels)) if len(pairs) % 2 else "".join(labels)
                partial = {"pair": len(pairs) + 1, "order": order}
            return sample(arms[arm])
        return invoke

    def record(_index, arm_index, value):
        nonlocal partial
        partial[labels[arm_index]] = value
        if all(arm in partial for arm in arms):
            pairs.append(partial)
            partial = None

    try:
        paired_samples([probe(arm) for arm in labels], count, warmup=False, on_sample=record)
    except (KeyboardInterrupt, OSError, RuntimeError, ValueError) as err:
        return {"pairs": pairs, "partial": partial, "failed_arm": stage,
                "reason": str(err) or type(err).__name__}
    return {"pairs": pairs, "partial": None}


def graph_time(row, state):
    return median([call["execution"]["eval_ns"] for call in row["batch"]["calls"] if call["state"] == state])


def sample_summary(comparison, calibration, physical, *, expected, seed, budget):
    if (comparison["partial"] is not None or calibration["partial"] is not None
            or len(comparison["pairs"]) != expected or len(calibration["pairs"]) != expected):
        return {"status": UNQUALIFIED, "reason": "incomplete batch pairs"}
    rows = comparison["pairs"]
    states = sorted({call["state"] for call in rows[0]["A"]["batch"]["calls"]})
    samples = {}
    for state in states:
        def timing(data):
            return [{"order": pair["order"], "a_ns": graph_time(pair["A"], state),
                     "b_ns": graph_time(pair["B"], state)} for pair in data["pairs"]]
        try:
            aa = summarize(timing(calibration), seed=seed, resamples=1000)
            ab = summarize(timing(comparison), seed=seed + 1, resamples=1000)
        except ValueError as err:
            samples[state] = {"status": UNQUALIFIED, "reason": str(err)}
            continue
        samples[state] = {"a_a": aa, "hir_vm": ab,
                          "same_binary_noise": regression_readout(aa, ab, budget)}
    rss = {}
    for arm in "AB":
        raw = ([pair[arm]["batch_process_peak_rss_bytes"] for pair in physical["pairs"]]
               if physical is not None and physical["partial"] is None else [])
        rss[arm] = ({"median_bytes": median(raw), "max_bytes": max(raw)}
                    if len(raw) == expected and all(type(x) is int and x > 0 for x in raw) else None)
    return {"per_batch_call_state": samples, "whole_batch_process_peak_rss": rss}


def validate_build(binary, receipt_path):
    version = run_cli(binary, "--version", cwd=ROOT, env=runtime_environment(0, LIMITS),
                      timeout=10, check=True).stdout.decode("ascii").strip()
    binary_hash = digest(binary.read_bytes())
    build = read_build_receipt(receipt_path, binary_hash)
    revision = tool_output(["git", "rev-parse", "HEAD"], ROOT)
    branch = tool_output(["git", "rev-parse", "--abbrev-ref", "HEAD"], ROOT)
    dirty = tool_output(["git", "status", "--porcelain"], ROOT)
    actual_lock = digest((ROOT / "Cargo.lock").read_bytes())
    if (build["revision"] != revision or build["cargo_lock_sha256"] != actual_lock
            or (build.get("release"), build.get("artifact"), build.get("prerequisite_revision"))
            != ("T.C.01", "transitus-c-embedding", BASE_REVISION)
            or build.get("cargo_features") != ["backend-audit"]
            or not branch or build.get("branch") != branch or dirty != ""
            or not version.startswith(f"{SCHEMA} ")):
        raise ValueError("embedding build receipt does not bind the exact clean checkout and probe")
    if (build["profile"] != "release" or not build["locked"] or not build["clean"]
            or not re.search(r"(?m)^release: 1\.85\.0$", build["rustc_vv"])
            or not build["cargo_version"].startswith("cargo 1.85.0 ")):
        raise ValueError("embedding receipt must attest a clean locked release on Rust and Cargo 1.85.0")
    return build, version


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--build-receipt", required=True, type=Path)
    parser.add_argument("--case", default="closed-root")
    parser.add_argument("--route", choices=ROUTES, default="reuse")
    parser.add_argument("--calls", type=int, default=8)
    parser.add_argument("--pairs", type=int, default=100)
    parser.add_argument("--sessions", type=int, default=2)
    parser.add_argument("--warmup-pairs", type=int, default=5)
    parser.add_argument("--phase-pairs", type=int, default=5)
    parser.add_argument("--timeout", type=float, default=30)
    parser.add_argument("--cpu", type=int)
    parser.add_argument("--controlled-host", action="store_true")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if (not 2 <= args.calls <= 128 or not 2 <= args.pairs <= 1000 or args.pairs % 2
            or not 1 <= args.sessions <= 10 or not 0 <= args.warmup_pairs <= 100
            or not 2 <= args.phase_pairs <= 100 or not math.isfinite(args.timeout) or args.timeout <= 0
            or args.cpu is not None and args.cpu < 0):
        parser.error("invalid finite run bounds")
    binary = args.binary.resolve()
    build, version = validate_build(binary, args.build_receipt)
    output = args.output.open("x", encoding="utf-8") if args.output else None
    try:
        fixture = load_fixtures()[args.case]
        rss_capture, rss_info = shared_rss()
        report = {
            "schema": RECEIPT, "release": "T.C.01", "cutover_authorized": False,
            "build": build, "binary_version": version, "runner_sha256": digest(Path(__file__).read_bytes()),
            "build_provenance": {
                "checked": ["probe executable SHA-256 and version", "current clean checkout, exact HEAD and branch",
                            "current Cargo.lock SHA-256"],
                "build_attested_only": ["clean and locked build", "profile", "features", "rustc", "Cargo version",
                                        "target", "rustflags"],
            },
            "manifest_sha256": digest(MANIFEST.read_bytes()), "source_sha256": digest(fixture.source),
            "stdout_sha256": digest(fixture.stdout), "expected_status": fixture.status, "case": fixture.name,
            "route": args.route, "calls_per_batch": args.calls, "limits": LIMITS,
            "rss_status": ("measuring in separate batch pairs" if rss_info
                           else "unavailable without a validated independent child launcher"),
            "rss_provider": rss_info,
            "rss_scope": ("one complete child process with preparation, seed when applicable, and fixed batch; "
                          "not an invocation peak; not Flux tracked memory"),
            "clock_scope": ("eval_ns for a single host API call including executable admission, startup, "
                            "execution and settlement; frontend, clone and raw readmission separate"),
            "paired_statistics_scope": ("each outer child-process pair contributes one median within "
                                        "each observed call state; inner calls are not independent replicates"),
            "requested_pairs": args.pairs, "discarded_warmup_pairs": args.warmup_pairs,
            "requested_phase_pairs": args.phase_pairs, "sessions": [],
            "qualification": {
                "status": UNQUALIFIED,
                "reason": ("embedding is supporting route evidence, not the CLI receipt or a cross-platform gate"),
            },
        }
        if args.controlled_host:
            report["user_declared_controlled_host"] = True
        with TemporaryDirectory(prefix="transitus-c-embedding-") as directory:
            cwd = Path(directory)
            paths = (cwd / "case.flx", cwd / "expected.out")
            paths[0].write_bytes(fixture.source)
            paths[1].write_bytes(fixture.stdout)
            offset = args.calls + int(args.route in ("clone", "readmit"))
            for session in range(1, args.sessions + 1):
                run = {"number": session, "start_unix_ns": time_ns(), "before": host_snapshot(args.cpu), "rows": []}
                report["sessions"].append(run)
                for policy in (0, 1):
                    row = {"optimize": policy, "phase_pairs": None, "comparison": None, "calibration": None,
                           "physical_rss": None}
                    run["rows"].append(row)

                    def sample(backend, mode="plain", audit=None, rss=None):
                        return invoke(binary, args.cpu, args.timeout, fixture, paths, backend, policy,
                                      args.route, mode, args.calls, audit=audit, rss=rss)

                    try:
                        proofs = {}
                        for backend in ("hir", "vm"):
                            sidecar = cwd / f"audit-{session}-{policy}-{backend}.jsonl"
                            sample(backend, audit=sidecar)
                            proofs[backend] = audits(sidecar, fixture, backend, policy, offset)
                        row["ownership"] = proofs
                    except (OSError, RuntimeError, ValueError) as err:
                        row["status"] = UNQUALIFIED
                        row["reason"] = f"missing accepted strict ownership/golden: {err}"
                        continue
                    reverse = bool(policy ^ (session - 1) % 2)
                    owners = {"A": "hir", "B": "vm"}
                    row["phase_pairs"] = series(lambda b: sample(b, mode="detail"), args.phase_pairs,
                                                reverse, owners)
                    try:
                        if args.warmup_pairs:
                            labels = ("vm", "hir") if reverse else ("hir", "vm")
                            paired_samples([lambda b=b: sample(b) for b in labels],
                                           args.warmup_pairs, warmup=False)
                    except (OSError, RuntimeError, ValueError) as err:
                        row["status"] = UNQUALIFIED
                        row["reason"] = f"warmup failed: {err}"
                        continue
                    row["calibration"] = series(sample, args.pairs, reverse, dict.fromkeys("AB", "hir"))
                    row["comparison"] = series(sample, args.pairs, reverse, owners)
                    if rss_info is not None:
                        row["physical_rss"] = series(lambda b: sample(b, rss=(rss_capture, rss_info)),
                                                     args.pairs, reverse, owners)
                    row["summary"] = sample_summary(row["comparison"], row["calibration"], row["physical_rss"],
                                                    expected=args.pairs, seed=20261204 + session * 2 + policy,
                                                    budget=3.0)
                    row["physical_rss_status"] = (
                        "unavailable" if row["physical_rss"] is None
                        else "incomplete" if row["physical_rss"]["partial"] is not None else "observed"
                    )
                    if any(row[k]["partial"] is not None for k in ("phase_pairs", "comparison", "calibration")):
                        row["status"] = UNQUALIFIED
                        row["reason"] = "one or more embedding series incomplete"
                    else:
                        row["status"] = "observed"
                run.update(end_unix_ns=time_ns(), after=host_snapshot(args.cpu))
        json.dump(report, output or sys.stdout, indent=2, allow_nan=False)
        (output or sys.stdout).write("\n")
    finally:
        if output:
            output.close()


if __name__ == "__main__":
    main()
