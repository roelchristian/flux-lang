#!/usr/bin/env python3
"""Compare two release Flux binaries on deterministic, end-to-end workloads."""
import argparse
import csv
from functools import partial
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from common import measurement, paired_samples, timed_output
from migration import fallible_io


def prepare(directory, *, modern):
    files = {}
    source = directory / "arithmetic.flx"
    source.write_text('<< "io";\n!{ ! io.print |{ .. 1 100000; ^ $ 2; +/ $ }; };\n')
    files["numeric pipeline (100,000 values)"] = ([source.name], "333338333350000\n")
    source = directory / "large-source.flx"
    source.write_text("".join(f"x{i} := + {i} (* {i} 2);\n" for i in range(4000)))
    files["lex/parse/check (4,000 declarations)"] = (["check", source.name], "")
    for groups in (32, 6000):
        data = directory / f"obs-{groups}.csv"
        with data.open("w", newline="") as handle:
            out = csv.writer(handle)
            out.writerow(["value", "bucket"])  # Deliberately not schema order.
            out.writerows((i, f"k{i % groups}") for i in range(6000))
        source = directory / f"group-{groups}.flx"
        source.write_text(f'''<< "io"; << "csv"; << "df";
obs :: {{ bucket:s; value:z; }};
summ(k:s,t:#obs) := .{{ bucket := k; total := +/ .value t; }};
!{{
  t:#obs := ! csv.read "{data.name}";
  a := df.agg &.bucket &summ t;
  ! io.print (# a);
  ! io.print (+/ .total a);
}};
''')
        files[f"typed CSV + aggregate (6,000 rows, {groups:,d} keys)"] = (
            [source.name], f"{groups}\n17997000\n")
    if modern:
        for (args, _expected) in files.values():
            path = directory / args[-1]
            path.write_text(fallible_io(path.read_text()))
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path, nargs="?")
    parser.add_argument("--runs", type=int, default=7)
    parser.add_argument("--legacy-before", action="store_true",
                        help="use pre-0.4.1 I/O source for the first binary")
    options = parser.parse_args()
    if options.runs < 3:
        parser.error("--runs must be at least 3")
    bins = [p.resolve(strict=True) for p in (options.before, options.after) if p]
    with TemporaryDirectory(prefix="flux-bench-") as temp:
        directories = [Path(temp) / str(i) for i in range(len(bins))]
        for cwd in directories:
            cwd.mkdir()
        workloads = prepare(directories[0], modern=not options.legacy_before)
        for cwd in directories[1:]:
            prepare(cwd, modern=True)
        results = {}
        for name, (args, expected) in workloads.items():
            probes = [
                partial(timed_output, binary, *args, expected=expected, cwd=cwd, check=True, text=True)
                for binary, cwd in zip(bins, directories)
            ]
            results[name] = list(map(measurement, paired_samples(probes, options.runs)))
        print(json.dumps({"runs": options.runs, "results": results}, indent=2))


if __name__ == "__main__":
    main()
