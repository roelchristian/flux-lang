#!/usr/bin/env python3
"""Independent exact calibration regression, including invalid-grid rejections."""
import argparse
import itertools
from pathlib import Path

from oracle_fixture import process_env, run_fixture

ROOT = Path(__file__).resolve().parents[1] / "fixtures/calibration"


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
    parser.add_argument("flux", type=lambda value: Path(value).resolve())
    args = parser.parse_args()
    expected = (ROOT / "expected.stdout").read_bytes()
    assert expected == oracle().encode("ascii"), "calibration snapshot differs from independent oracle"
    for optimize in ("0", "1"):
        env = process_env({"FLUX_OPTIMIZE": optimize, "NO_COLOR": "1"})
        result = run_fixture(args.flux, ROOT / "calibration.flx", mode="",
                             env=env, input=b"", timeout=20, check=False)
        assert (result.returncode, result.stdout.replace(b"\r\n", b"\n"), result.stderr) == (0, expected, b""), result
    print("Calibration: exact calculation and handled rejections agree under both policies")


if __name__ == "__main__":
    main()
