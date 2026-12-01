#!/usr/bin/env python3
"""Compare shared specimens against either a legacy or a modern typed oracle."""
import argparse
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

from common import run_cli

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "tests" / "fixtures" / "pre-corpus"
EXAMPLES = {
    "permutation.flx": (),
    "observations.flx": (),
    "csv-grid.flx": ("observations.csv",),
    "pipeline.flx": (),
    "monitoring.flx": ("monitoring.csv",),
}
LEGACY_REVISION = "e3136d7942a40659478907aefd1791dd3d6db04d"
LEGACY_SPECIMENS = {
    "exact": '<< "io"; !{ ! io.print + [1 2 3] 4q; ! io.print / 3 7; };',
    "order": '<< "io"; f(x:z):z := + x 1; !{ ! io.print |{ 4; f $; + $ $ }; };',
    "exit": "!{ 17 };",
    "shape-failure": '<< "io"; !{ ! io.print * [1 2 3] [4 5]; };',
    "short-circuit": '<< "io"; !{ ! io.print ?{ 1b : 2q; _ : / 1 0; }; };',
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


def invoke(executable, name, *, typed, legacy=False, oracle_tree=None):
    with TemporaryDirectory(prefix="flux-diff-") as temporary:
        directory = Path(temporary)
        if name in EXAMPLES:
            examples = directory / "examples"
            examples.mkdir()
            script = f"examples/{name}"
            for data in EXAMPLES[name]:
                shutil.copyfile(FIXTURES / data, examples / data)
            if legacy and oracle_tree is None:
                raw = subprocess.check_output(
                    ["git", "show", f"{LEGACY_REVISION}:{script}"],
                    cwd=ROOT,
                )
            else:
                origin = oracle_tree / script if legacy else FIXTURES / name
                raw = origin.read_bytes()
            (directory / script).write_bytes(raw)
        else:
            script = name + ".flx"
            specimens = LEGACY_SPECIMENS if legacy else CANONICAL_SPECIMENS
            (directory / script).write_text(specimens[name], encoding="ascii")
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
        help="run the canonical specimens through the oracle's typed backend",
    )
    args = cli.parse_args()
    if args.typed_oracle and args.oracle_tree is not None:
        cli.error("--oracle-tree applies only to a legacy oracle")
    oracle, candidate = (p.resolve(strict=True) for p in (args.oracle, args.candidate))
    for name in (*EXAMPLES, *CANONICAL_SPECIMENS):
        expected = invoke(
            oracle, name,
            typed=args.typed_oracle,
            legacy=not args.typed_oracle,
            oracle_tree=args.oracle_tree,
        )
        actual = invoke(candidate, name, typed=True)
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
