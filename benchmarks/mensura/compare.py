"""Run the Mensura exact calibration workload; unavailable peers are not successes."""
import argparse
import hashlib
import itertools
from pathlib import Path
import shlex
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent
SOURCES = {
    "flux": "calibration.flx",
    "j": "calibration.ijs",
    "kona": "calibration.k",
    "bqn": "calibration.bqn",
    "uiua": "calibration.ua",
    "haskell": "calibration.hs",
    "julia": "calibration.jl",
    "polars": "calibration_polars.py",
}


def oracle():
    # Independently index by coordinate instead of sorting, joining, or reshaping.
    keys = tuple(itertools.product((1, 2), (1, 2, 3)))
    readings = {(2, 3): 2100, (1, 2): 950, (2, 1): 1975,
                (1, 3): 1075, (2, 2): 2000, (1, 1): 1025}

    def solve(rows):
        by_key = {(sensor, period): value for sensor, period, value in rows}
        if len(rows) != len(keys) or set(by_key) != set(keys):
            return "invalid grid"
        if any(not -1_000_000 <= value <= 1_000_000 for value in by_key.values()):
            return "invalid range"
        residuals = [by_key[s, p] - 1000 * s for s, p in keys]
        return " ".join(map(str, (sum(residuals[:3]), sum(residuals[3:]),
                                  sum(x*x for x in residuals),
                                  sum(abs(x) > 50 for x in residuals))))

    rows = [(s, p, value) for (s, p), value in readings.items()]
    return "\n".join((solve(rows), solve(rows[:-1] + [(1, 2, 1025)]),
                      solve([(2, 3, 1_000_001)] + rows[1:]))) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--run", action="append", nargs=3, default=[],
        metavar=("PEER", "VERSION", "COMMAND"),
        help="one peer, version label, and quoted command prefix; source path is appended",
    )
    parser.add_argument("--check-report", action="store_true",
                        help="check that recorded source counts and digests are current")
    args = parser.parse_args()
    requested = {}
    for name, version, command in args.run:
        argv = shlex.split(command)
        if name not in SOURCES or name in requested or not argv or not version:
            parser.error(f"invalid or duplicate --run for {name!r}")
        argv[0] = str(Path(argv[0]).resolve()) if "/" in argv[0] else argv[0]
        requested[name] = (version, argv)

    expected = (ROOT / "expected.stdout").read_bytes()
    if expected != oracle().encode("ascii"):
        print("Expected snapshot does not match the independent oracle.")
        return 1
    print("| Peer | Bytes | Scalars | Lines | SHA-256 (prefix) | Runtime | Verification |")
    print("|---|---:|---:|---:|---|---|---|")
    failures = []
    measured = []
    for name, filename in SOURCES.items():
        source = (ROOT / filename).read_bytes().replace(b"\r\n", b"\n")
        utf8 = source.decode("utf-8")
        version, outcome = "—", "Not run"
        if name in requested:
            version, argv = requested[name]
            with tempfile.TemporaryDirectory() as directory:
                src = Path(directory) / filename
                src.write_bytes(source)
                try:
                    result = subprocess.run(
                        [*argv, str(src)], cwd=directory, stdin=subprocess.DEVNULL,
                        stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=20,
                        check=False,
                    )
                    stdout = result.stdout.replace(b"\r\n", b"\n")
                    if result.returncode or stdout != expected or result.stderr:
                        raise ValueError(f"exit={result.returncode}, stdout={stdout!r}, stderr={result.stderr!r}")
                except (OSError, subprocess.TimeoutExpired, ValueError) as error:
                    failures.append(f"{name}: {error}")
                    outcome = "Failed"
                else:
                    outcome = "Passed"
        prefix = (f"| {name} | {len(source)} | {len(utf8)} | {len(utf8.splitlines())} | "
                  f"`{hashlib.sha256(source).hexdigest()[:12]}`")
        measured.append(prefix)
        print(f"{prefix} | {version} | {outcome} |")
    if args.check_report:
        rows = (ROOT / "report.md").read_text(encoding="utf-8").splitlines()[2:]
        if [row.rsplit(" | ", 2)[0] for row in rows] != measured:
            failures.append("Recorded measurements differ from current sources; rerun the affected peers.")
    for failure in failures:
        print(failure)
    return int(bool(failures))


if __name__ == "__main__":
    raise SystemExit(main())
