#!/usr/bin/env python3
"""Measure actual Flux ingress routes and expose gaps without certifying cutover."""

import argparse
from dataclasses import dataclass
from hashlib import sha256 as hash_bytes
import json
import os
from pathlib import Path
import platform
import re
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter_ns

from common import paired_samples, process_env, sha256
from transitus import CORPUS, COUNTS, FORBIDDEN, PHASES, read_audit

RESOURCES = ("work_units", "input_bytes", "output_bytes")
MAX_AUDIT_BYTES = 256 * 1024
STRUCTURE = b"[2 2]\n[19 22 43 50]\n"
EMBEDDING = b"embedding: source, prepared, admitted, authority, replay, cancel, malformed HIR\n"


@dataclass(frozen=True)
class Probe:
    route: str
    name: str
    args: tuple
    audit_route: str
    stdout: bytes = b""
    status: int = 0
    stdin: bytes = b""
    diagnostics: tuple = ()


def probes(include_embedding):
    # Include the current closed scalar and reusable suspension paths, plus
    # a broader representative. Cheap positive probes cannot hide fallback.
    for name, path, stdout, status in (
        ("closed", CORPUS / "closed-root.flx", b"", 42),
        ("suspended", CORPUS / "ordinary-suspension.flx", b"", 42),
        ("structured", CORPUS / "structure.flx", STRUCTURE, 0),
        ("actio", CORPUS / "actio-ii/mixed.flx", b"", 17),
    ):
        yield Probe("ordinary", name, (path,), "cli", stdout, status)
        yield Probe("checked", name, ("run-hir", path), "cli", stdout, status)
        # phases returns status zero for successful timing, not the action's
        # normal status; ordinary/checked/profile verify the actual status.
        yield Probe("phases", name, ("phases", path), "phases", stdout)
        yield Probe("profile", name, ("profile", path), "profile", stdout, status)
    yield Probe("repl", "typed-session", ("repl",), "repl", b"z\n42 : z\n3 : z\n",
                stdin=(CORPUS / "session.txt").read_bytes(),
                diagnostics=(b"<repl>:1:15:", b"`;` is reserved"))
    if include_embedding:
        yield Probe("embedding", "host-probe", (), "embedding", EMBEDDING)


def metric_rows(payload, required):
    rows = {}
    for line in payload.splitlines():
        if not re.fullmatch(rb"[a-z_][a-z_0-9]*\t[0-9]+", line):
            raise ValueError(f"malformed metric row: {line!r}")
        name, value = line.decode("ascii").split("\t")
        if name in rows:
            raise ValueError(f"duplicate metric {name}")
        rows[name] = int(value)
    if not set(required).issubset(rows):
        raise ValueError(f"missing metrics: {sorted(set(required) - rows.keys())}")
    return rows


def observed(probe, child):
    if child.returncode != probe.status or child.stdout != probe.stdout:
        raise ValueError(f"unexpected status or stdout: {child.returncode}, {child.stdout!r}")
    if probe.route == "phases":
        metrics = metric_rows(child.stderr, PHASES)
        if any(metrics[k] <= 0 for k in PHASES):
            raise ValueError("invalid zero phase timing")
        return ("phases", tuple(sorted(metrics))), metrics
    if probe.route == "profile":
        header, _, body = child.stderr.partition(b"\n")
        if header != b"Resource profile":
            raise ValueError(f"unexpected profile header: {header!r}")
        metrics = metric_rows(body, RESOURCES)
        return ("profile", tuple(metrics[k] for k in RESOURCES)), metrics
    if bool(child.stderr) != bool(probe.diagnostics) or any(
        prefix not in child.stderr for prefix in probe.diagnostics
    ):
        raise ValueError(f"unexpected diagnostics: {child.stderr!r}")
    return ("exact", child.stderr), {}


def execute(binary, probe, settings):
    start = perf_counter_ns()
    child = subprocess.run([binary, *probe.args], input=probe.stdin, capture_output=True,
                           env=settings, timeout=30)
    elapsed = perf_counter_ns() - start
    stable, metrics = observed(probe, child)
    measured = {"wall_ns": elapsed}
    if probe.route == "phases":
        measured.update({k: metrics[k] for k in PHASES})
    return stable, metrics, measured


def unique_pairs(pairs):
    result = {}
    for name, value in pairs:
        if name in result:
            raise ValueError(f"duplicate backend audit key: {name}")
        result[name] = value
    return result


def audit_summary(path, probe):
    if not path.is_file() or path.stat().st_size > MAX_AUDIT_BYTES:
        raise ValueError("missing or oversized backend audit")
    # Don't let the JSON decoder silently replace an earlier counter or
    # attribute. read_audit independently checks shape, cardinality,
    # primitive types and backend consistency against the live counts.
    raw = path.read_text(encoding="utf-8")
    if not raw.endswith("\n"):
        raise ValueError("incomplete backend audit")
    rows = [json.loads(line, object_pairs_hook=unique_pairs) for line in raw.splitlines()]
    summary = read_audit(path, probe.audit_route, (), strict=False)
    summary["records"] = rows
    summary["sampled_vm_only"] = all(
        row["backend"] == "vm" and not any(row[k] for k in FORBIDDEN) for row in rows
    )
    return summary


def run_probe(probe, binaries, optimize, preview, repeats, sidecar):
    env = process_env({"NO_COLOR": "1", "FLUX_OPTIMIZE": str(optimize)})
    cand_env = dict(env)
    if preview and probe.route != "embedding":
        cand_env["FLUX_REGISTRUM"] = "1"
    settings = (env, cand_env)
    ref, cand = (execute(binary, probe, options)
                 for binary, options in zip(binaries, settings))
    if ref[0] != cand[0]:
        raise ValueError(f"reference/candidate observed states disagree: {ref[0]!r} vs {cand[0]!r}")
    if sidecar.exists():
        raise ValueError("refusing a stale backend audit")
    audited = execute(binaries[1], probe, {**cand_env, "FLUX_BACKEND_AUDIT": str(sidecar)})
    if audited[0] != cand[0]:
        raise ValueError("backend instrumentation changed the observed outcome")
    proof = audit_summary(sidecar, probe)

    def checked(binary, options):
        state, _, measurement = execute(binary, probe, options)
        if state != ref[0]:
            raise ValueError("timed repetition changed the observed outcome")
        return measurement

    before, after = paired_samples(
        [lambda binary=binary, options=options: checked(binary, options)
         for binary, options in zip(binaries, settings)], repeats,
    )
    measurements = {
        key: {
            "reference_samples": [s[key] for s in before],
            "candidate_samples": [s[key] for s in after],
            "reference_median": median(s[key] for s in before),
            "candidate_median": median(s[key] for s in after),
        }
        for key in before[0]
    }
    row = {
        "route": probe.route, "fixture": probe.name, "optimize": optimize,
        "status": probe.status, "audit": proof, "timings": measurements,
    }
    if probe.route == "profile":
        row["logical_resources"] = {key: ref[1][key] for key in RESOURCES}
    return row


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("reference", type=Path)
    cli.add_argument("candidate", type=Path)
    cli.add_argument("--reference-probe", type=Path)
    cli.add_argument("--candidate-probe", type=Path)
    options = cli.add_mutually_exclusive_group()
    options.add_argument("--registrum-preview", action="store_true")
    options.add_argument("--require-vm-only", action="store_true",
                         help="fail if any sampled default route uses the reference evaluator")
    cli.add_argument("--runs", type=int, default=5)
    args = cli.parse_args()
    if args.runs < 1:
        cli.error("--runs must be positive")
    if bool(args.reference_probe) != bool(args.candidate_probe):
        cli.error("supply both embedding probes or neither")
    binaries = tuple(p.resolve(strict=True) for p in (args.reference, args.candidate))
    embedding = tuple(p.resolve(strict=True) for p in
                      (args.reference_probe, args.candidate_probe)) if args.reference_probe else ()
    selected = list(probes(bool(embedding)))
    report = {
        "schema": 1, "kind": "sampled-ingress-census", "cutover_eligible": False,
        "platform": platform.platform(),
        "runner_sha256": sha256(Path(__file__).resolve()),
        "fixtures": {
            Path(arg).name: sha256(arg) for probe in selected
            for arg in probe.args if isinstance(arg, Path)
        } | {"repl_stdin": hash_bytes(next(p.stdin for p in selected if p.route == "repl")).hexdigest()},
        "candidate_selection": "cli-registrum-opt-in" if args.registrum_preview else "default",
        "paired_runs": args.runs, "binary_sha256": {
            label: sha256(binary) for label, binary in zip(
                ("reference", "candidate", "reference_embedding", "candidate_embedding"),
                (*binaries, *embedding),
            )
        },
        "load_average_start": os.getloadavg() if hasattr(os, "getloadavg") else None,
        "observations": [], "unmeasured_routes": [] if embedding else ["embedding"],
        "errors": [],
    }
    with TemporaryDirectory(prefix="flux-transitus-route-") as directory:
        for index, probe in enumerate(selected):
            for optimize in (0, 1):
                try:
                    report["observations"].append(
                        run_probe(probe, embedding if probe.route == "embedding" else binaries,
                                  optimize, args.registrum_preview, args.runs,
                                  Path(directory) / f"{index}-{optimize}.jsonl")
                    )
                except (ValueError, OSError, subprocess.SubprocessError) as error:
                    report["errors"].append(f"{probe.route}/{probe.name}/opt={optimize}: {error}")
    report["load_average_end"] = os.getloadavg() if hasattr(os, "getloadavg") else None
    report["sampled_route_blockers"] = [
        f"{row['route']}/{row['fixture']}/opt={row['optimize']}"
        for row in report["observations"] if not row["audit"]["sampled_vm_only"]
    ] + report["unmeasured_routes"]
    totals = {key: 0 for key in COUNTS}
    by_route = {}
    for row in report["observations"]:
        for key, count in row["audit"]["counts"].items():
            totals[key] += count
        aggregate = by_route.setdefault(row["route"], {
            "observations": 0, "executions": 0, "backends": {},
        })
        aggregate["observations"] += 1
        aggregate["executions"] += row["audit"]["executions"]
        for backend, count in row["audit"]["backends"].items():
            aggregate["backends"][backend] = aggregate["backends"].get(backend, 0) + count
    report["observed_backend_counts"] = totals
    report["routes"] = by_route
    print(json.dumps(report, indent=2))
    return int(bool(report["errors"] or (args.require_vm_only and report["sampled_route_blockers"])))


if __name__ == "__main__":
    raise SystemExit(main())
