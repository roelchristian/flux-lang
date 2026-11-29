#!/usr/bin/env python3
"""Time the checked frontend and evaluator in a Flux release build.

Parsing includes local module discovery and loading. Evaluation includes stdout
writes for scripts with an entry; declaration-only workloads do not run their
initializers. Use compare.py for end-to-end timings including process startup.
"""
import argparse
from functools import partial
from pathlib import Path
from statistics import median
import subprocess
from tempfile import TemporaryDirectory

from common import arithmetic_declarations, paired_samples, process_env, run_fixture
from paired import phase_metrics


def workloads():
    for n in [100, 500, 1000]:
        yield f"decl-{n}", "".join(f"x{i} := {i};\n" for i in range(n))
        yield f"generic-{n}", "id(x) := x;\n" + "".join(
            f"x{i} := id {i if i % 2 == 0 else chr(34) + str(i) + chr(34)};\n" for i in range(n)
        )
    for n in [10, 50, 150]:
        yield f"depth-{n}", "x := " + "+ 1 " * n + "0;\n"
    for n in [10, 50, 150]:
        yield f"width-{n}", "r := .{ " + "".join(f"f{i} := {i}; " for i in range(n)) + "};\n"
    yield "evaluation-range", '<< "io"; !{ ^{ ^? ! io.print +/ (.. 1 10000); () } };\n'
    yield "caret-recovery-10000", """
err :: { | odd; };
classify(x:z):z^err := ^{
    ?{ = (% x 2) 1 : ^: odd; _ : x; }
};
retain(x:z):z := ^= classify x { odd : 0; };
!{
    total := +/ (@: &retain (.. 1 10000));
    ?{ = total 25005000 : 0n; _ : 1n; }
};
"""


def arithmetic_workloads():
    for n in [500, 1000, 2000, 4000, 8000]:
        yield f"arithmetic-decl-{n}", arithmetic_declarations(n)


def local_dependency_workloads():
    for n in (64, 256, 1024):
        chain = [f"    f{i}(x) := f{i + 1} x;" for i in range(n - 1)]
        chain.append(f"    f{n - 1}(x) := x;")
        for order, declarations in (("forward", chain), ("backward", reversed(chain))):
            source = "\n".join(["demo(u:()) := {", *declarations, "    f0 1z", "};", ""])
            yield f"local-{order}-{n}", source


def layout_workloads(tacit=False):
    for n in (100, 1000, 4000, 8000):
        yield f"offside-bindings-{n}", "".join(
            f"x{i} :=\n    + {i} (* {i} 2)\n" for i in range(n)
        )
        yield f"offside-scopes-{n}", "".join(
            f"x{i} := =>\n    y := {i}\n    + y 2\n" for i in range(n)
        )
        yield f"inline-scopes-{n}", "x := [" + "=> (1z) " * n + "]\n"
        if tacit:
            yield f"tacit-inline-{n}", "".join(
                f"f{i}/2 : z -> z -> z => + (* $1 $2) $2\n" for i in range(n)
            )
            yield f"tacit-trees-{n}", "".join(
                f"f{i}/2 : z -> z -> z =>\n    +\n        * $1 $2\n        $2\n"
                for i in range(n)
            )


def post_structura_workloads():
    for n in (1000, 4000):
        definitions = [f"f{i} := @ &+ {i}z\n" for i in range(n)]
        uses = [f"v{i} : z := @ f{i} {i}z\n" for i in range(n)]
        yield f"partials-delayed-{n}", "".join(definitions + uses[::-1]), ""
        yield f"partials-inline-{n}", "".join(
            text for pair in zip(definitions, uses) for text in pair
        ), ""
        yield f"direct-control-{n}", "".join(f"v{i} : z := + {i}z {i}z\n" for i in range(n)), ""
        yield f"known-partials-control-{n}", (
            "f(x:z,y:z):z := + x y\n"
            + "".join(f"f{i} := @ &f {i}z\n" for i in range(n))
            + "".join(uses[::-1])
        ), ""
    yield "scalar-tail-control-100000", """loop(n:n, acc:n):n := ? =>
    = n 0n : acc
    _ : loop (- n 1n) (+ acc 1n)
!^ =>
    ! print loop 100000n 0n
""", "100000\n"
    for n in (300, 3000):
        yield f"sequence-peel-{n}", f"""walk(xs:[z], n:n):n := ?= xs =>
    [] : n
    [_ | rest] : walk rest (+ n 1n)
!^ =>
    ! print walk (.. 1z {n}z) 0n
""", f"{n}\n"
    for n in (200, 800, 2000):
        lhs = "".join(f"    .{{ slot := {i}z; scale := 1.00d }} : {i}z;\n" for i in range(n))
        rhs = "".join(f"    .{{ scale := 1.0d; slot := {i}z }} : {i}z;\n" for i in reversed(range(n)))
        yield f"dictionary-equality-{n}", (
            "a := #{\n" + lhs + "}\nb := #{\n" + rhs + "}\n!^ =>\n    ! print (== a b)\n"
        ), "1b\n"


def monas_workloads():
    for n in (6, 10):
        lo = n * (n + 1) // 2
        for mode, expression in (
            ("collect", f"@// (@: &branch (.. 1z {n}z))"),
            ("traverse", f"@>/ &branch (.. 1z {n}z)"),
        ):
            source = f"""branch(x: z): [z] := [x (+ x 1z)]
choices : [[z]] := {expression}
!^ =>
    ! print (# choices, +/ (?! .: 1n choices), +/ (?! .: (# choices) choices))
"""
            yield f"monas-{mode}-{n}", source, f"({2**n}, {lo}, {lo + n})\n"
    source = """branch(x: z): [z] := ? =>
    = x 1z : [x]
    = x 2z : []
    _      : [// 1z 0z]
choices : [[z]] := @>/ &branch (.. 1z 1000z)
!^ =>
    ! print choices
"""
    yield "monas-traverse-empty-prefix", source, "[]\n"


def sample(binary, script, timeout, expected=None, overrides=None):
    result = run_fixture(binary, script, mode="phases", text=True, timeout=timeout, env=process_env(overrides))
    result.check_returncode()
    if expected is not None and result.stdout != expected:
        raise RuntimeError(f"{script.name}: expected {expected!r}, got {result.stdout!r}")
    return phase_metrics(result.stderr, strict=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--runs", type=int, default=5)
    families = parser.add_mutually_exclusive_group()
    families.add_argument(
        "--arithmetic-only", action="store_true",
        help="profile the arithmetic-declaration scaling workloads from compare.py",
    )
    families.add_argument(
        "--local-dependencies", action="store_true",
        help="profile long forward and backward local callable dependency chains",
    )
    families.add_argument("--layout", action="store_true", help="profile offside parsing")
    families.add_argument("--tacit-layout", action="store_true",
                          help="profile offside parsing including tacit prefix trees")
    families.add_argument("--post-structura", action="store_true",
                          help="verify and time inference, sequence tails and dictionary equality")
    families.add_argument("--monas", action="store_true",
                          help="verify and time ordered contextual sequence choices")
    parser.add_argument("--reference", action="store_true", help="disable runtime optimisations")
    parser.add_argument("--metrics", action="store_true", help="include work and tracked allocation counters")
    parser.add_argument("--work-limit", type=int, help="override the logical work allowance in both arms")
    parser.add_argument("--baseline", type=Path, help="pair samples against a second release binary")
    cli = parser.parse_args()
    if cli.runs < 3:
        parser.error("--runs must be at least 3")
    if cli.work_limit is not None and cli.work_limit < 1:
        parser.error("--work-limit must be positive")
    path = cli.binary.resolve(strict=True)
    baseline = cli.baseline.resolve(strict=True) if cli.baseline else None
    specimens = (
        arithmetic_workloads() if cli.arithmetic_only
        else local_dependency_workloads() if cli.local_dependencies
        else layout_workloads(cli.tacit_layout) if cli.layout or cli.tacit_layout
        else workloads()
    )
    specs = (
        post_structura_workloads() if cli.post_structura
        else monas_workloads() if cli.monas
        else ((name, source, None) for name, source in specimens)
    )
    # The legacy fixture families keep their historical lexer. Monas exercises
    # canonical compound spellings not available in that mode.
    overrides = {"FLUX_HISTORICAL_SYNTAX": "0"} if cli.monas else {}
    if cli.work_limit is not None:
        overrides["FLUX_MAX_WORK"] = str(cli.work_limit)
    elif cli.post_structura:
        # Weighted structural comparisons require 12,048,013 units for this corpus.
        overrides["FLUX_MAX_WORK"] = "16000000"
    if cli.reference:
        overrides["FLUX_OPTIMIZE"] = "0"
    if cli.metrics:
        overrides["FLUX_MACHINA_METRICS"] = "1"
    with TemporaryDirectory(prefix="flux-phases-") as directory:
        for name, source, expected in specs:
            script = Path(directory) / (name + ".flx")
            script.write_text(source, encoding="ascii")
            timeout = 60 if cli.local_dependencies or cli.layout or cli.tacit_layout or cli.post_structura or cli.monas else None
            probe = partial(sample, path, script, timeout, expected, overrides)
            try:
                warmup = probe()
                probes = [probe]
                if baseline is not None:
                    reference = partial(sample, baseline, script, timeout, expected, overrides)
                    reference()
                    probes.append(reference)
                runs, *other = paired_samples(probes, cli.runs, warmup=False)
            except subprocess.TimeoutExpired:
                if cli.post_structura or cli.monas:
                    raise
                print(f"{name}: individual run exceeded 60 s", flush=True)
            except subprocess.CalledProcessError as error:
                if cli.post_structura or cli.monas:
                    raise RuntimeError(f"{name}: {error.stderr.strip()}") from error
                print(f"{name}: {error.stderr.strip()}", flush=True)
            else:
                candidate = {k: median(x[k] for x in runs) for k in warmup}
                metrics = [f"{k}={v:.0f}" for k, v in candidate.items()]
                if other:
                    reference = {k: median(x[k] for x in other[0]) for k in warmup}
                    metrics.extend(f"baseline_{k}={v:.0f}" for k, v in reference.items())
                print(name, *metrics, flush=True)


if __name__ == "__main__":
    main()
