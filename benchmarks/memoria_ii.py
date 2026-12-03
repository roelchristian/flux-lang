#!/usr/bin/env python3
"""Measure Memoria II workloads with verified, outputless Flux executions."""
import argparse
import json
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory

from common import paired_samples, process_env, run_fixture


def workloads(n):
    sum_n = n * (n + 1) // 2
    plus_seven = sum_n + 7 * n
    for kind, decl in (
        ("monomorphic", "identity(x:z):z := x"),
        ("polymorphic", "identity(x) := x"),
    ):
        yield kind, decl, f"+/ (@: (identity .) (.. 1z {n}z))", sum_n

    for kind, body in (
        ("saturated", "    add x 7z"),
        ("partial", "    part := @ &add x\n    @ part 7z"),
    ):
        yield (kind, f"add(x:z,y:z):z := + x y\nstep(x:z):z := =>\n{body}",
               f"+/ (@: step (.. 1z {n}z))", plus_seven)

    maker_body = """    unrelated := .. 1z 64z
    base := + x (:z (# unrelated))
    local(y:z):z := + base y"""
    yield ("nonescaping", f"step(x:z):z := =>\n{maker_body}\n    local 7z",
           f"+/ (@: step (.. 1z {n}z))", sum_n + 71*n)
    yield ("escaping",
           f"make(x:z):z -> z := =>\n{maker_body}\n    &local\ncall(f:z -> z):z := @ f 7z",
           f"+/ (@: call (@: make (.. 1z {n}z)))", sum_n + 71*n)

    yield ("recursive-scalar", """sumdown(n:z,acc:z):z := ? =>
    = n 0z : acc
    _ : sumdown (- n 1z) (+ acc n)""", f"sumdown {n}z 0z", sum_n)
    yield ("recursive-aggregate", """sumseq(xs:[z],acc:z):z := ?= xs =>
    [] : acc
    [next | rest] : sumseq rest (+ acc next)""", f"sumseq (.. 1z {n}z) 0z", sum_n)

    yield ("repeated-records", "row(x:z) := .{ key := x, amount := + x 7z, ready := 1b }",
           f"+/ (@: .amount (@: row (.. 1z {n}z)))", plus_seven)


def metrics(report, title=None):
    lines = report.splitlines()
    if title is not None and (not lines or lines.pop(0) != title):
        raise RuntimeError(f"Missing {title!r} report: {report!r}")
    result = {}
    for line in lines:
        key, value = line.split("\t")
        if key in result:
            raise RuntimeError(f"Duplicate metric {key!r}")
        result[key] = int(value)
    return result


def invoke(binary, script, mode, env):
    result = run_fixture(binary, script, mode=mode, env=env, timeout=60, text=True)
    if result.returncode or result.stdout:
        raise RuntimeError(
            f"{script.stem}/{mode}: expected exit 0 with no stdout; "
            f"got {result.returncode}: {result.stdout!r}, {result.stderr!r}"
        )
    return result.stderr


def observe(binary, script, env):
    report = metrics(invoke(binary, script, "profile", env), "Resource profile")
    released = report.get("reservation_released_bytes")
    if released is not None and released + report["tracked_live_bytes"] != report["tracked_cumulative_bytes"]:
        raise RuntimeError(f"{script.stem}: reservation ledger does not reconcile")
    return report


def timings(binary, script, env):
    result = metrics(invoke(binary, script, "phases", env))
    fields = ("parse_ns", "resolve_ns", "infer_ns", "elaborate_ns", "eval_ns")
    if set(result) != set(fields):
        raise RuntimeError("Timing arm must not collect execution counters")
    return {
        "prep_ns": sum(result[field] for field in fields[:-1]),
        "eval_ns": result["eval_ns"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--baseline", type=Path, help="verify and time an earlier Flux binary")
    parser.add_argument("--items", type=int, default=512)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--reference", action="store_true", help="disable optimization in both arms")
    parser.add_argument("--machina", action="store_true",
                        help="include separately sampled 0.91.01 execution counters when supported")
    cli = parser.parse_args()
    if not 1 <= cli.items <= 1_024 or cli.runs < 3:
        parser.error("--items must be 1–1024 and --runs must be at least 3")
    binaries = {"candidate": cli.binary.resolve(strict=True)}
    if cli.baseline:
        binaries["baseline"] = cli.baseline.resolve(strict=True)
    env = process_env({"FLUX_OPTIMIZE": "0"} if cli.reference else {})
    with TemporaryDirectory(prefix="flux-memoria-") as td:
        for label, declarations, expression, expected in workloads(cli.items):
            script = Path(td) / (label + ".flx")
            script.write_text(
                f"{declarations}\n! =>\n    total := {expression}\n"
                f"    ? =>\n        = total {expected}z : 0n\n        _ : 1n\n",
                encoding="ascii",
            )
            row = {}
            for arm, binary in binaries.items():
                # Verify via the ordinary CLI (unlike phases, it relays the
                # action's exit status) and also in the observed execution.
                stderr = invoke(binary, script, None, env)
                if stderr:
                    raise RuntimeError(f"{label}/{arm}: unexpected normal diagnostic {stderr!r}")
                report = observe(binary, script, env)
                row[arm] = {"profile": report}
                if cli.machina:
                    observed = metrics(invoke(
                        binary, script, "phases", {**env, "FLUX_EXECUTION_METRICS": "1"},
                    ))
                    counters = {k: v for k, v in observed.items() if not k.endswith("_ns")}
                    row[arm]["machina"] = counters or None
            probes = [lambda b=b: timings(b, script, env) for b in binaries.values()]
            for arm, samples in zip(binaries, paired_samples(probes, cli.runs)):
                row[arm]["timing"] = {
                    key: int(median(s[key] for s in samples)) for key in samples[0]
                }
            print(json.dumps({"workload": label, "items": cli.items, **row}, sort_keys=True), flush=True)


if __name__ == "__main__":
    main()
