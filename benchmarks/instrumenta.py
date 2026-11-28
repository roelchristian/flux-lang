#!/usr/bin/env python3
"""Benchmark repeated piped REPL inspections with checked transcripts."""
import argparse
from functools import partial
import json
from pathlib import Path
import platform
from tempfile import TemporaryDirectory

from common import measurement, paired_samples, process_env, run_cli, sha256, timed_cli


def sample(binary, directory, request, expected_tail):
    res, elapsed = timed_cli(
        binary, cwd=directory, env=process_env(), input=request, text=True, timeout=90,
    )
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
    warm = run_cli(
        binary, cwd=directory, input=prefix + command + "\n:quit\n",
        text=True, timeout=90, env=process_env(),
    )
    if warm.returncode or warm.stderr or not warm.stdout.startswith("loaded sample.flx\n"):
        raise ValueError(warm.stderr or warm.stdout)
    line = warm.stdout.splitlines()[1:]
    if command.startswith(":type ") and line != ["z"]:
        raise ValueError(f"unexpected type: {line!r}")
    if command.startswith(":sig ") and not any("idy" in row and "z" in row for row in line):
        raise ValueError(f"unexpected signature: {line!r}")
    request = prefix + (command + "\n") * repeats + ":quit\n"
    probe = partial(sample, binary, directory, request, line * repeats)
    samples, = paired_samples([probe], runs)
    return samples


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
                results.append({"arm": label, "declarations": declarations, **measurement(measurements)})

    def identity(path):
        return {"path": str(path), "sha256": sha256(path)}

    print(json.dumps({"platform": platform.platform(), "repeats": args.repeats,
                      "binaries": {"after": identity(binary), "before": identity(before) if before else None},
                      "runs": args.runs, "scope": "load + repeated static REPL inspection + output",
                      "results": results}, indent=2))


if __name__ == "__main__":
    main()
