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

from common import paired_samples, process_env, run_cli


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
        # Mirror the arithmetic declarations in compare.py (4000-decl case).
        yield f"arithmetic-decl-{n}", "".join(
            f"x{i} := + {i} (* {i} 2);\n" for i in range(n)
        )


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


def sample(binary, script, timeout):
    result = run_cli(binary, "phases", script, text=True, timeout=timeout, env=process_env())
    result.check_returncode()
    return {k: int(v) for k, v in (line.split("\t") for line in result.stderr.splitlines())}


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
    parser.add_argument("--baseline", type=Path, help="pair samples against a second release binary")
    cli = parser.parse_args()
    if cli.runs < 3:
        parser.error("--runs must be at least 3")
    path = cli.binary.resolve(strict=True)
    baseline = cli.baseline.resolve(strict=True) if cli.baseline else None
    specimens = (
        arithmetic_workloads() if cli.arithmetic_only
        else local_dependency_workloads() if cli.local_dependencies
        else layout_workloads(cli.tacit_layout) if cli.layout or cli.tacit_layout
        else workloads()
    )
    with TemporaryDirectory(prefix="flux-phases-") as directory:
        for name, source in specimens:
            script = Path(directory) / (name + ".flx")
            script.write_text(source, encoding="ascii")
            timeout = 60 if cli.local_dependencies or cli.layout or cli.tacit_layout else None
            probe = partial(sample, path, script, timeout)
            try:
                warmup = probe()
                probes = [probe]
                if baseline is not None:
                    reference = partial(sample, baseline, script, timeout)
                    reference()
                    probes.append(reference)
                runs, *other = paired_samples(probes, cli.runs, warmup=False)
            except subprocess.TimeoutExpired:
                print(f"{name}: individual run exceeded 60 s", flush=True)
            except subprocess.CalledProcessError as error:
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
