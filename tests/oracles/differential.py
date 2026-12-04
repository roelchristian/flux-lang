#!/usr/bin/env python3
"""Compare current canonical specimens across two Flux executables."""
import argparse
from pathlib import Path
import shutil
import sys
from tempfile import TemporaryDirectory

from oracle_fixture import run_cli

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = ROOT / "tests" / "fixtures" / "pre-corpus"
EXAMPLES = {
    "permutation.flx": (),
    "observations.flx": (),
    "csv-grid.flx": ("observations.csv",),
    "pipeline.flx": (),
    "monitoring.flx": ("monitoring.csv",),
}
CANONICAL_SPECIMENS = {
    "exact": """<< io
!^ =>
    ^? ! io.print + [1z 2z 3z] 4q
    ^? ! io.print / 3z 7z
    ()
""",
    "order": """<< io
f(x:z):z := + x 1z
value := | =>
    4z
    f $
    + $ $
!^ =>
    ^? ! io.print value
    ()
""",
    "exit": "! =>\n    17n\n",
    "shape-failure": """<< io
!^ =>
    ^? ! io.print * [1z 2z 3z] [4z 5z]
    ()
""",
    "short-circuit": """<< io
value : q := ? =>
    1b : 2q
    _  : / 1z 0z
!^ =>
    ^? ! io.print value
    ()
""",
}


def invoke(executable, name):
    with TemporaryDirectory(prefix="flux-diff-") as temporary:
        directory = Path(temporary)
        if name in EXAMPLES:
            examples = directory / "examples"
            examples.mkdir()
            script = f"examples/{name}"
            for data in EXAMPLES[name]:
                shutil.copyfile(FIXTURES / data, examples / data)
            raw = (FIXTURES / name).read_bytes()
            (directory / script).write_bytes(raw)
        else:
            script = name + ".flx"
            (directory / script).write_text(CANONICAL_SPECIMENS[name], encoding="ascii")
        checked = run_cli(executable, "check", script, cwd=directory)
        process = run_cli(executable, "run-hir", script, cwd=directory)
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
    args = cli.parse_args()
    oracle, candidate = (p.resolve(strict=True) for p in (args.oracle, args.candidate))
    for name in (*EXAMPLES, *CANONICAL_SPECIMENS):
        expected = invoke(oracle, name)
        actual = invoke(candidate, name)
        wanted_exit = {"exit": 17, "shape-failure": 1}.get(name, 0)
        if actual[0] != 0 or actual[2] != wanted_exit:
            print(f"{name}: canonical fixture did not produce the intended check and runtime statuses: {actual!r}",
                  file=sys.stderr)
            return 1
        if expected != actual:
            print(f"{name}: oracle={expected!r}, candidate={actual!r}", file=sys.stderr)
            return 1
        print(f"{name}: match")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
