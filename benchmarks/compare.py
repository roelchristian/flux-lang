#!/usr/bin/env python3
"""Compare two release Flux binaries on deterministic, end-to-end workloads."""
import argparse
import csv
from functools import partial
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from common import arithmetic_declarations, measurement, paired_samples, timed_output


def prepare(directory, *, modern):
    def write(name, source):
        (directory / name).write_text(source)
        return name

    pipeline = ('!^ =>\n    ^? ! io.print (| =>\n'
                '        .. 1 100000\n        ** $ 2\n        +/ $\n    )\n')
    numeric = write("arithmetic.flx", ('<< "io"\n' + pipeline) if modern else
                    '<< "io";\n!{ ! io.print |{ .. 1 100000; ^ $ 2; +/ $ }; };\n')
    declarations = write("large-source.flx", arithmetic_declarations(4000) if modern else
                         "".join(f"x{i} := + {i} (* {i} 2);\n" for i in range(4000)))
    files = {
        "numeric pipeline (100,000 values)": ([numeric], "333338333350000\n"),
        "lex/parse/check (4,000 declarations)": (["check", declarations], ""),
    }
    for groups in (32, 6000):
        data = directory / f"obs-{groups}.csv"
        with data.open("w", newline="") as handle:
            out = csv.writer(handle)
            out.writerow(["value", "bucket"])  # Deliberately not schema order.
            out.writerows((i, f"k{i % groups}") for i in range(6000))
        legacy_source = f'''<< "io"; << "csv"; << "df";
obs :: {{ bucket:s; value:z; }};
summ(k:s,t:#obs) := .{{ bucket := k; total := +/ .value t; }};
!{{
  t:#obs := ! csv.read "{data.name}";
  a := df.agg &.bucket &summ t;
  ! io.print (# a);
  ! io.print (+/ .total a);
}};
'''
        canonical_source = f'''<< "io"
<< "csv"
<< "df"
obs ::
    bucket:s
    value:z
summ(k:s,t:#obs) := .{{ bucket := k, total := +/ .value t }}
!^ =>
    t:#obs := ^? ! csv.read "{data.name}"
    a := df.agg &.bucket &summ t
    ^= ! io.print (# a) =>
        _ : ()
    ^= ! io.print (+/ .total a) =>
        _ : ()
    ()
'''
        name = write(f"group-{groups}.flx", canonical_source if modern else legacy_source)
        files[f"typed CSV + aggregate (6,000 rows, {groups:,d} keys)"] = (
            [name], f"{groups}\n17997000\n")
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
