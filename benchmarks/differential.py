#!/usr/bin/env python3
"""Compare shared specimens against either a legacy or a modern typed oracle."""
import argparse
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

from common import run_cli
from migration import fallible_io

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "tests" / "fixtures" / "pre-corpus"
EXAMPLES = {
    "permutation.flx": (),
    "observations.flx": (),
    "csv-grid.flx": ("observations.csv",),
    "pipeline.flx": (),
    "monitoring.flx": ("monitoring.csv",),
}
SPECIMENS = {
    "exact": '<< "io"; !{ ! io.print + [1 2 3] 4q; ! io.print / 3 7; };',
    "order": '<< "io"; f(x:z):z := + x 1; !{ ! io.print |{ 4; f $; + $ $ }; };',
    "exit": "!{ 17 };",
    "shape-failure": '<< "io"; !{ ! io.print * [1 2 3] [4 5]; };',
    "short-circuit": '<< "io"; !{ ! io.print ?{ 1b : 2q; _ : / 1 0; }; };',
}


def invoke(executable, name, source, *, typed=False, legacy=False, oracle_tree=None):
    with TemporaryDirectory(prefix="flux-diff-") as temporary:
        directory = Path(temporary)
        if source is None:
            examples = directory / "examples"
            examples.mkdir()
            script = f"examples/{name}"
            for data in EXAMPLES[name]:
                shutil.copyfile(FIXTURES / data, examples / data)
            if legacy and oracle_tree is None:
                raw = subprocess.check_output(
                    ["git", "show", f"e3136d7942a40659478907aefd1791dd3d6db04d:{script}"],
                    cwd=ROOT,
                )
            else:
                origin = oracle_tree / script if legacy else FIXTURES / name
                raw = origin.read_bytes()
            (directory / script).write_bytes(raw)
        else:
            script = name + ".flx"
            (directory / script).write_text(source if legacy else fallible_io(source), encoding="ascii")
        checked = run_cli(executable, "check", script, cwd=directory)
        process = run_cli(executable, *(("run-hir",) if typed else ()), script, cwd=directory)
        response = directory / "summary.csv"
        return (
            checked.returncode,
            checked.stdout,
            process.returncode,
            process.stdout.replace(b"\r\n", b"\n"),
            response.read_bytes() if response.exists() else None,
        )


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("oracle", type=Path)
    cli.add_argument("candidate", type=Path)
    cli.add_argument("--oracle-tree", type=Path, help="checkout with pre-0.4.1 examples")
    cli.add_argument(
        "--typed-oracle",
        action="store_true",
        help="run current fallible-I/O specimens through the oracle's typed backend",
    )
    args = cli.parse_args()
    if args.typed_oracle and args.oracle_tree is not None:
        cli.error("--oracle-tree applies only to a legacy oracle")
    oracle, candidate = (p.resolve(strict=True) for p in (args.oracle, args.candidate))
    for name, source in [*((n, None) for n in EXAMPLES), *SPECIMENS.items()]:
        expected = invoke(
            oracle, name, source,
            typed=args.typed_oracle,
            legacy=not args.typed_oracle,
            oracle_tree=args.oracle_tree,
        )
        actual = invoke(candidate, name, source, typed=True)
        if expected != actual:
            print(f"{name}: oracle={expected!r}, candidate={actual!r}", file=sys.stderr)
            return 1
        print(f"{name}: match")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
