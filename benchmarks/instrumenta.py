#!/usr/bin/env python3
"""Benchmark repeated piped REPL inspections with checked transcripts."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
from statistics import median
from tempfile import TemporaryDirectory
from time import perf_counter_ns


def sample(binary, directory, request, expected_tail):
    env = {key: value for key, value in os.environ.items() if not key.upper().startswith("FLUX_")}
    start = perf_counter_ns()
    res = subprocess.run(
        [binary], cwd=directory, env=env, input=request, text=True,
        capture_output=True, check=False, timeout=90,
    )
    elapsed = (perf_counter_ns() - start) / 1e6
    if res.returncode or res.stderr:
        raise ValueError(f"REPL rejected the workload: {res.stderr}")
    rows = res.stdout.splitlines()
    if not rows or rows[0] != "loaded sample.flx" or rows[1:] != expected_tail:
        raise ValueError(f"unexpected transcript for {request[17:100]!r}: {rows[:6]!r}")
    return elapsed


def measure(binary, directory, command, repeats, runs):
    prefix = ":load sample.flx\n"
    # Learn the exact rendering from one checked success (different releases
    # may add metadata to :sig); require every later output to match it.
    warm = subprocess.run(
        [binary], cwd=directory, input=prefix + command + "\n:quit\n",
        text=True, capture_output=True, timeout=90, check=False,
        env={k: v for k, v in os.environ.items() if not k.upper().startswith("FLUX_")},
    )
    if warm.returncode or warm.stderr or not warm.stdout.startswith("loaded sample.flx\n"):
        raise ValueError(warm.stderr or warm.stdout)
    line = warm.stdout.splitlines()[1:]
    if command.startswith(":type ") and line != ["z"]:
        raise ValueError(f"unexpected type: {line!r}")
    if command.startswith(":sig ") and not any("idy" in row and "z" in row for row in line):
        raise ValueError(f"unexpected signature: {line!r}")
    request = prefix + (command + "\n") * repeats + ":quit\n"
    sample(binary, directory, request, line * repeats)
    return [sample(binary, directory, request, line * repeats) for _ in range(runs)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--before", type=Path, help="optional baseline with :type support")
    parser.add_argument("--declarations", type=int, nargs="+", default=[32, 256, 1024])
    parser.add_argument("--repeats", type=int, default=24)
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    if (args.runs < 3 or not 1 <= args.repeats <= 100
            or not all(1 <= size <= 4000 for size in args.declarations)):
        parser.error("use at least three runs, 1–100 repeats and 1–4,000 declarations")
    binary = args.binary.resolve(strict=True)
    before = args.before.resolve(strict=True) if args.before else None
    results = []
    with TemporaryDirectory(prefix="flux-instrumenta-") as tmp:
        directory = Path(tmp)
        for declarations in args.declarations:
            (directory / "sample.flx").write_text(
                "idy(x:z):z := x;\n" + "".join(f"x{i}:z := {i or 1}z;\n" for i in range(declarations)),
                encoding="ascii",
            )
            for label, executable, cmd in [
                ("after/type", binary, ":type idy 4z"),
                ("after/signature", binary, ":sig idy"),
                *([("before/type", before, ":type idy 4z")] if before else []),
            ]:
                measurements = measure(executable, directory, cmd, args.repeats, args.runs)
                results.append({"arm": label, "declarations": declarations,
                                "median_ms": round(median(measurements), 3),
                                "samples_ms": [round(v, 3) for v in measurements]})
    def identity(path):
        digest = hashlib.sha256()
        with path.open("rb") as file:
            while chunk := file.read(1 << 20):
                digest.update(chunk)
        return {"path": str(path), "sha256": digest.hexdigest()}

    print(json.dumps({"platform": platform.platform(), "repeats": args.repeats,
                      "binaries": {"after": identity(binary), "before": identity(before) if before else None},
                      "runs": args.runs, "scope": "load + repeated static REPL inspection + output",
                      "results": results}, indent=2))


if __name__ == "__main__":
    main()
