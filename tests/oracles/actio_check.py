"""Compare Actio's native stack cutoff and logical work against exact main."""

from argparse import ArgumentParser
from itertools import product
from pathlib import Path
import re
from tempfile import TemporaryDirectory

from oracle_fixture import process_env, run_fixture


SOURCE = """<< act
step(depth:n):!n := ! =>
    ? (= depth 0n) 0n (! (act.bind &step (act.pure (- depth 1n))))
! =>
    value := ! (step {depth}n)
    ? (= value 0n) 42n 41n
"""


def check(reference, candidate):
    binaries = [reference.resolve(strict=True), candidate.resolve(strict=True)]
    depths = fuels = 0
    with TemporaryDirectory(prefix="flux-actio-") as directory:
        path = Path(directory) / "nested.flx"
        for optimize, vm in product((0, 1), repeat=2):
            env = process_env({"FLUX_OPTIMIZE": str(optimize),
                               "FLUX_REGISTRUM": str(vm), "NO_COLOR": "1"})

            def run_all(mode="run-hir", **settings):
                return [run_fixture(binary, path, mode=mode, timeout=10,
                                    text=True, env={**env, **settings})
                        for binary in binaries]

            def compare(label, **settings):
                old, new = [(r.returncode, r.stdout, r.stderr) for r in run_all(**settings)]
                if old != new:
                    raise RuntimeError(f"opt={optimize} vm={vm} {label}: {old!r} != {new!r}")
                return old

            last_success = None
            for depth in range(24):
                path.write_text(SOURCE.format(depth=depth), encoding="ascii")
                observed = compare(f"depth={depth}")
                if observed == (42, "", ""):
                    last_success = depth
                depths += 1
            if last_success is None:
                raise RuntimeError("nested action never reached the expected successful result")

            path.write_text(SOURCE.format(depth=3), encoding="ascii")
            counts = []
            for result in run_all("phases", FLUX_MACHINA_METRICS="1"):
                work = re.search(r"^work_units\t(\d+)$", result.stderr, re.M)
                if result.returncode != 0 or result.stdout or work is None:
                    raise RuntimeError(f"logical work unavailable: {result!r}")
                counts.append(int(work.group(1)))
            if counts[0] != counts[1] or not 1 < counts[0] < 1_000:
                raise RuntimeError(f"unexpected logical-work counts: {counts}")
            for cap in range(1, counts[0] + 2):
                compare(f"max_work={cap}", FLUX_MAX_WORK=str(cap))
                fuels += 1
            print(f"opt={optimize} vm={vm} depth={last_success} work={counts[0]}")
    print(f"Matched {depths} depth and {fuels} work-budget comparisons.")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    check(args.reference, args.candidate)
