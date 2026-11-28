#!/usr/bin/env python3
"""Measure three ordered exact-key joins on growing, overlapping tables."""
import argparse
from functools import partial
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory

from common import paired_samples, timed_output


def fixture(rows):
    half = rows // 2
    source = f'''
<< "df";
left := #: .{{ k := .. 1z {rows}z; }};
right := #: .{{ k := .. {half + 1}z {rows + half}z; }};
!{{
    ok := # (*= &.k &.k left right);
    total := # (*? &.k &.k left right);
    miss := # (df.anti &.k &.k left right);
    ^= ! print (ok,total,miss) {{ _ : (); }};
}};
'''
    return source, f"({rows - half}, {rows}, {half})\n"


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("binary", type=Path)
    cli.add_argument("--runs", type=int, default=7)
    args = cli.parse_args()
    binary = args.binary.resolve(strict=True)
    if args.runs < 3:
        cli.error("at least three measured runs are required")
    with TemporaryDirectory(prefix="flux-relational-") as work:
        path = Path(work) / "sample.flx"
        for rows in (1000, 6000, 12000):
            source, output = fixture(rows)
            path.write_text(source, encoding="ascii")
            probe = partial(timed_output, binary, "run-hir", path, expected=output, text=True)
            timings, = paired_samples([probe], args.runs)
            print(f"rows={rows} median_ms={median(timings):.3f}")


if __name__ == "__main__":
    main()
