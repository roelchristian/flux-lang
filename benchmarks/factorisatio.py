#!/usr/bin/env python3
"""Compare matched repeated real LU solves with and without retained factors."""

import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from common import process_env, run_cli


def array(cells, *shape):
    dims = " ".join(f"{n}n" for n in shape)
    data = " ".join(f"{x}r" for x in cells)
    return f"form [{dims}] [{data}]"


def source(n, count, retained):
    entries = [4 if i == j else -1 if abs(i - j) == 1 else 0
               for i in range(n) for j in range(n)]
    rows = ["<< lin", f"a := {array(entries, n, n)}", "missing:?array[r] := ?0"]
    if retained:
        rows += ["no_solver:?(array[r] -> array[r]^linerr) := ?0",
                 "solve := ^= lin.lu_solver a =>", "    _ : ?! no_solver"]
    for i in range(count):
        cells = [(col + i) % 10 - 5 for col in range(n)]
        rhs = array(cells, n)
        invocation = f"@ solve ({rhs})" if retained else f"lin.solve a ({rhs})"
        rows += [f"x{i} := ^= {invocation} =>", "    _ : ?! missing"]
    rows += ["!^ =>", *(f"    ! print (,. x{i})" for i in range(count))]
    return "\n".join(rows) + "\n"


def profile(binary, file, n, count, retained, optimize):
    file.write_text(source(n, count, retained), encoding="ascii")
    env = process_env({"FLUX_OPTIMIZE": optimize, "FLUX_REGISTRUM": "0"})
    run = run_cli(binary, "profile", file, text=True, env=env, timeout=60)
    if run.returncode:
        raise RuntimeError(run.stderr)
    cells = dict(line.split("\t", 1) for line in run.stderr.splitlines() if "\t" in line)
    return run.stdout, {key: int(cells[key]) for key in ("work_units", "tracked_peak_bytes")}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--dimension", type=int, default=24, choices=range(2, 33),
                        metavar="2–32")
    parser.add_argument("--solves", type=int, default=8, choices=range(2, 17),
                        metavar="2–16")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    with TemporaryDirectory(prefix="flux-factorisatio-") as work:
        file = Path(work) / "verify.flx"
        print(f"real LU: {args.solves} independent RHS vectors, dimension {args.dimension}")
        for optimize in ("0", "1"):
            before, baseline = profile(binary, file, args.dimension, args.solves, False, optimize)
            after, retained = profile(binary, file, args.dimension, args.solves, True, optimize)
            if before != after or len(after.splitlines()) != args.solves:
                raise ValueError(f"solve values differ at FLUX_OPTIMIZE={optimize}")
            if retained["work_units"] >= baseline["work_units"]:
                raise ValueError(f"retention did not save logical work at FLUX_OPTIMIZE={optimize}")
            print(f"optimize={optimize}, repeat={baseline}, retain={retained}")


if __name__ == "__main__":
    main()
