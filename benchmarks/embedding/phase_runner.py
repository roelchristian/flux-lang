#!/usr/bin/env python3
"""Build a private probe, then report separately timed Flux compilation and prepared runs."""

import argparse
from fnmatch import fnmatchcase
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from harness.common import sha256
from harness.corpus import MANIFEST, ROOT, cases
from harness.protocol import (Execution, host_snapshot, runtime_environment, strict_object,
                      summarize, tool_output)


SOURCE = Path(__file__).with_name("phase_probe.rs")
PROBE_SCHEMA = "flux-ferrum-phase-probe-v1"
BUILD_SCHEMA = "flux-ferrum-phase-build-v1"
REPORT_SCHEMA = "flux-ferrum-phase-report-v1"
PHASES = ("compile_wall_ns", "load_parse_ns", "resolution_ns", "inference_ns", "elaboration_ns")
RESOURCES = ("work_units", "input_bytes", "output_bytes", "tracked_peak_bytes", "peak_frames")


def positive(value):
    parsed = int(value)
    if not 1 <= parsed <= 10000:
        raise argparse.ArgumentTypeError("expected 1..10000")
    return parsed


def nonnegative(value):
    return 0 if value == "0" else positive(value)


def numbers(fields):
    if not all(re.fullmatch(r"0|[1-9][0-9]*", value) for value in fields):
        raise ValueError("probe emitted noncanonical integers")
    return tuple(map(int, fields))


def read_probe(data, *, kind, rounds, warmups, policy=None, status=0):
    if kind not in {"compile", "prepared"}:
        raise ValueError("unknown phase protocol")
    if not data.endswith(b"\n") or b"\r" in data:
        raise ValueError("probe must emit a complete canonical TSV result")
    lines = [line.split("\t") for line in data.decode("ascii").splitlines()]
    header = [PROBE_SCHEMA, kind, str(rounds), str(warmups)]
    if kind == "prepared":
        header.extend(("1", str(policy), str(status)))
    if lines[0] != header or len(lines) != rounds + 1:
        raise ValueError("unexpected phase, counts, admission count, optimizer policy, or fixture status")
    rows = []
    for index, line in enumerate(lines[1:]):
        if line[0] != str(index) or len(line) != (7 if kind == "compile" else 9):
            raise ValueError("wrong phase row shape or sequence number")
        if kind == "compile":
            *timings, sources = numbers(line[1:])
            if not sources or not timings[0] or sum(timings[1:]) > timings[0]:
                raise ValueError("invalid compile timings or missing source")
            rows.append({**dict(zip(PHASES, timings)), "source_fragments": sources})
        else:
            order = "BA" if (index + warmups) % 2 else "AB"
            if line[1] != order:
                raise ValueError("phase probe did not counterbalance observation order")
            plain, profiled, *metrics = numbers(line[2:])
            if min(plain, profiled) == 0:
                raise ValueError("prepared durations are not positive")
            rows.append({"order": order, "a_ns": plain, "b_ns": profiled,
                         **dict(zip(RESOURCES, metrics))})
    return rows


def run_probe(probe, args, cwd, timeout, cpu):
    proc, _ = Execution(probe, args, cwd, runtime_environment(1, {}), timeout, cpu).run()
    if proc.returncode or proc.stderr:
        raise RuntimeError(f"probe {args[0]} exited {proc.returncode}: {proc.stderr[:700]!r}")
    return proc.stdout


def build(args):
    library = args.library.resolve(strict=True)
    default_depdir = library.parent if library.parent.name == "deps" else library.parent / "deps"
    depdir = (args.dependencies or default_depdir).resolve(strict=True)
    if not depdir.is_dir():
        raise ValueError("--dependencies must identify the library dependency directory")
    compiler = str(args.rustc)
    version = tool_output([compiler, "-vV"])
    if not version or not re.search(r"(?m)^release: 1\.85\.0$", version):
        raise ValueError("probe requires pinned Rust 1.85.0 compatible with the linked rlib")
    host_line = re.search(r"(?m)^host: (\S+)$", version)
    if host_line is None:
        raise ValueError("pinned rustc did not provide a native target")
    target = host_line[1]
    if not re.fullmatch(r"[0-9a-f]{40}", args.revision):
        raise ValueError("provide full source revision for the linked library")
    original = sha256(library)
    source_hash = sha256(SOURCE)
    args.output = args.output.resolve()
    with TemporaryDirectory(prefix="ferrum-phase-link-", dir=args.output.parent) as temp:
        output = Path(temp, "phase_probe.exe" if os.name == "nt" else "phase_probe")
        subprocess.run([
            compiler, "--edition=2021", "--crate-name", "flux_ferrum_phase_probe",
            "-D", "warnings", "-C", ("opt-level=3" if args.library_profile == "release" else "opt-level=0"),
            "--extern", f"flux_lang={library}", "-L", f"dependency={depdir}", SOURCE,
            "-o", output,
        ], cwd=ROOT, check=True, timeout=120)
        if sha256(library) != original or sha256(SOURCE) != source_hash:
            raise ValueError("linked library or probe source changed during build")
        if run_probe(output, ("self-test",), Path(temp), 15, None) != self_test_signature():
            raise ValueError("linked probe failed fresh state test")
        os.link(output, args.output)
    return {
        "schema": BUILD_SCHEMA,
        "driver_source_sha256": source_hash,
        "probe_sha256": sha256(args.output),
        "library_sha256": original,
        "library_revision_attested": args.revision,
        "library_profile_attested": args.library_profile,
        "rustc_vv": version,
        "native_target": target,
        "self_test": "pass",
    }


def self_test_signature():
    return f"{PROBE_SCHEMA}\tself-test\t1\t16\t32\n".encode("ascii")


def select_cases(directory, selectors):
    workloads = cases(directory)
    for source in selectors:
        if not any(fnmatchcase(case.id, source) for case in workloads):
            raise ValueError(f"unknown case selector: {source}")
    return [case for case in workloads if any(fnmatchcase(case.id, glob) for glob in selectors)]


def read_build(path, probe_hash):
    data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=strict_object)
    if not isinstance(data, dict) or data.get("schema") != BUILD_SCHEMA or data.get("probe_sha256") != probe_hash:
        raise ValueError("invalid build receipt or executable SHA mismatch")
    for field, width in (("driver_source_sha256", 64), ("library_sha256", 64),
                         ("library_revision_attested", 40)):
        if not isinstance(data.get(field), str) or not re.fullmatch(f"[0-9a-f]{{{width}}}", data[field]):
            raise ValueError(f"invalid or missing build provenance: {field}")
    if (data.get("library_profile_attested") not in ("debug", "release")
            or not isinstance(data.get("rustc_vv"), str)
            or not re.search(r"(?m)^release: 1\.85\.0$", data["rustc_vv"])
            or not isinstance(data.get("native_target"), str)
            or not data["native_target"]
            or data.get("self_test") != "pass"):
        raise ValueError("incomplete linked probe build receipt")
    return data


def file_identity(case):
    return {"source_sha256": sha256(case.source), "oracle_sha256": sha256(case.oracle),
            "inputs_sha256": {path.name: sha256(path) for path in case.inputs},
            "expected_stdout_sha256": hashlib.sha256(case.expected).hexdigest()}


def run(args):
    probe = args.probe.resolve(strict=True)
    digest = sha256(probe)
    host_before = host_snapshot(args.cpu)
    report = {
        "schema": REPORT_SCHEMA, "probe_sha256": digest, "certified": False,
        "library_build": read_build(args.build_receipt, digest) if args.build_receipt else None,
        "rounds": args.rounds, "warmups": args.warmups, "manifest_sha256": sha256(MANIFEST),
        "host_before": host_before, "rows": [],
        "runtime_policy": "library defaults; explicit optimized or unoptimized prepared execution",
        "excludes": ["process startup", "external rendering or pipe latency", "report generation"],
    }
    with TemporaryDirectory(prefix="ferrum-phase-trials-") as folder:
        directory = Path(folder)
        if run_probe(probe, ("self-test",), directory, args.timeout_s, args.cpu) != self_test_signature():
            raise ValueError("prepared probe failed to prove fresh stdin and evaluator state")
        report["fresh_state_control"] = {
            "admitted_graphs": 1, "distinct_stdin_values": 16, "checked_executions": 32,
            "nonzero_status": 23,
        }
        chosen = select_cases(directory, args.case or ["tail-recursion/medium", "matrix-contraction/medium",
                                                      "module-loading/medium", "composite-settlement/reference"])
        for oracle in sorted({case.oracle for case in chosen if case.size == "reference"}):
            reference = subprocess.run([sys.executable, "-I", "-B", oracle],
                                       cwd=ROOT, capture_output=True, timeout=args.timeout_s)
            if reference.returncode or reference.stderr:
                raise RuntimeError(f"oracle {oracle.name} failed: {reference.stderr[:500]!r}")
        stdin = directory / "empty.stdin"
        stdin.write_bytes(b"")
        expected = directory / "expected.stdout"
        count_args = (str(args.rounds), str(args.warmups))
        for case in chosen:
            identity = file_identity(case)
            row = {"case": case.id, "items": case.items, "item_unit": case.unit, **identity}
            if args.regime != "prepared":
                response = run_probe(probe, ("compile", str(case.source), *count_args),
                                     case.source.parent, args.timeout_s, args.cpu)
                phases = read_probe(response, kind="compile", rounds=args.rounds, warmups=args.warmups)
                source_count = 1 + sum(p.suffix == ".flx" for p in case.inputs)
                if any(trial["source_fragments"] != source_count for trial in phases):
                    raise ValueError(f"{case.id}: wrong number of loaded source fragments")
                row["compile"] = {"samples": phases,
                                  "median_ns": {phase: median(p[phase] for p in phases) for phase in PHASES}}
            if args.regime != "compile":
                expected.write_bytes(case.expected)
                observed = []
                for policy in sorted(set(args.policy or (0, 1))):
                    response = run_probe(
                        probe,
                        ("prepared", str(case.source), str(expected), str(stdin), "0",
                         str(policy), *count_args),
                        case.source.parent, args.timeout_s, args.cpu)
                    trial = read_probe(response, kind="prepared", rounds=args.rounds,
                                       warmups=args.warmups, policy=policy)
                    work = {item["work_units"] for item in trial}
                    if len(work) != 1 or any(
                        r["input_bytes"] or r["output_bytes"] != len(case.expected) for r in trial
                    ):
                        raise ValueError(f"{case.id}: profile work or I/O was not reproducible")
                    observed.append({
                        "optimize": policy, "admissions": 1, "fresh_host_per_execution": True,
                        "executions_checked": (args.rounds + args.warmups) * 2,
                        "samples": trial, "profile_observer_effect": summarize(trial, seed=743, resamples=2000),
                    })
                row["prepared"] = observed
            if identity != file_identity(case):
                raise ValueError(f"{case.id}: fixture, oracle, or dependency changed while measuring")
            report["rows"].append(row)
    if sha256(probe) != digest or sha256(MANIFEST) != report["manifest_sha256"]:
        raise ValueError("probe executable or corpus manifest changed while measuring")
    report["host_after"] = host_snapshot(args.cpu)
    return report


def parser():
    cli = argparse.ArgumentParser(description=__doc__)
    modes = cli.add_subparsers(dest="mode", required=True)
    link = modes.add_parser("build", help="link against an already-built core library")
    link.add_argument("--library", required=True, type=Path)
    link.add_argument("--dependencies", type=Path, help="Rust dependency artifact directory")
    link.add_argument("--library-profile", required=True, choices=("debug", "release"))
    link.add_argument("--revision", required=True, help="attested linked library source revision")
    link.add_argument("--rustc", default="rustc")
    link.add_argument("--output", required=True, type=Path, help="new probe executable")
    link.add_argument("--receipt", type=Path, help="optional new receipt file instead of stdout")
    probe = modes.add_parser("run", help="read measured isolated elapsed intervals")
    probe.add_argument("probe", type=Path)
    probe.add_argument("--build-receipt", type=Path)
    probe.add_argument("--regime", choices=("both", "compile", "prepared"), default="both")
    probe.add_argument("--case", action="append", help="corpus family/size glob")
    probe.add_argument("--policy", choices=(0, 1), type=int, action="append")
    probe.add_argument("--rounds", type=positive, default=22)
    probe.add_argument("--warmups", type=nonnegative, default=2)
    probe.add_argument("--timeout-s", type=positive, default=120, help="whole probe subprocess")
    probe.add_argument("--cpu", type=nonnegative, help="pin all probe subprocesses to an allowed Linux CPU")
    probe.add_argument("--output", type=Path, help="new JSON report, or stdout if omitted")
    return cli


def main(argv=None):
    cli = parser()
    args = cli.parse_args(argv)
    destination = args.receipt if args.mode == "build" else args.output
    for out in (destination, args.output if args.mode == "build" else None):
        if out and (out.exists() or out.is_symlink()):
            cli.error(f"output already exists: {out}")
    if args.mode == "build" and destination and destination.resolve() == args.output.resolve():
        cli.error("probe and receipt destinations must be different")
    if args.mode == "run" and args.cpu is not None and (
        not hasattr(os, "sched_getaffinity") or args.cpu not in os.sched_getaffinity(0)
        or shutil.which("taskset") is None
    ):
        cli.error("requested CPU must be in the allowed Linux taskset")
    try:
        result = build(args) if args.mode == "build" else run(args)
        output = json.dumps(result, indent=2, allow_nan=False) + "\n"
        if destination is None:
            sys.stdout.write(output)
        else:
            with destination.open("x", encoding="utf-8") as file:
                file.write(output)
    except (ValueError, RuntimeError, OSError, subprocess.SubprocessError) as error:
        print(f"Ferrum phases: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
