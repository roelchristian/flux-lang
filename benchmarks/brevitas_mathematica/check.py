"""Check the mathematical examples under both backend requests and policies."""

import argparse
import json
import math
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]
ENTRIES = {
    "examples/mathematics/bratu.flx",
    "examples/mathematics/hamiltonian.flx",
    "examples/mathematics/least-squares.flx",
    "examples/mathematics/matrix-contraction.flx",
    "examples/modules/algebra/contraction-demo.flx",
    "examples/modules/algebra/contraction-edges.flx",
    "examples/statistics/monte-carlo.flx",
    "examples/statistics/weighted-regression.flx",
}
MASK = (1 << 64) - 1


def monte_carlo(count, state):
    def uniform():
        nonlocal state
        state = (state + 0x9E3779B97F4A7C15) & MASK
        word = (state ^ (state >> 30)) * 0xBF58476D1CE4E5B9 & MASK
        word = (word ^ (word >> 27)) * 0x94D049BB133111EB & MASK
        return ((word ^ (word >> 31)) >> 11) / (1 << 53)

    return sum(uniform() ** 2 + uniform() ** 2 <= 1 for _ in range(count))


def bratu_peak(lo, hi):
    def error(theta):
        return 2 * (theta / math.cosh(theta / 2)) ** 2 - 3

    assert error(lo) * error(hi) < 0
    for _ in range(60):
        m = (lo + hi) / 2
        if error(lo) * error(m) <= 0:
            hi = m
        else:
            lo = m
    return 2 * math.log(math.cosh((lo + hi) / 4))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("flux", type=lambda path: Path(path).resolve())
    args = parser.parse_args()
    entries = json.loads((ROOT / "examples/manifest.json").read_text())
    expected = {e["entry"]: e["stdout"] for e in entries if e["entry"] in ENTRIES}
    assert set(expected) == ENTRIES
    hits = monte_carlo(4096, 2026)
    assert abs(4 * hits / 4096 - math.pi) < 0.15
    assert expected["examples/statistics/monte-carlo.flx"] == f"ok ({hits}, 1b)\n"
    bratu = (ROOT / "examples/mathematics/bratu.flx").read_text()
    for peak in (bratu_peak(1, 2), bratu_peak(3, 6)):
        assert f"{peak:.10f}"[:-1] in bratu
    # The analytic even-parity vector has equal entries on equal-potential
    # corners. Check it against an independently constructed four-node stencil.
    energy = 2.25 - math.hypot(1, 0.075)
    ratio = 2.325 - energy
    vector = (1, ratio, ratio, 1)
    diagonal = (2.325, 2.175, 2.175, 2.325)
    for i, neighbours in enumerate(((1, 2), (0, 3), (0, 3), (1, 2))):
        image = diagonal[i] * vector[i] - sum(vector[j] for j in neighbours) / 2
        assert math.isclose(image, energy * vector[i], abs_tol=1e-14)
    assert expected["examples/mathematics/hamiltonian.flx"] == "(1b, 1b)\n"
    for path, stdout in sorted(expected.items()):
        for backend in ("0", "1"):
            for optimize in ("0", "1"):
                process = subprocess.run(
                    [args.flux, path],
                    cwd=ROOT,
                    env={
                        **os.environ,
                        "FLUX_REGISTRUM": backend,
                        "FLUX_OPTIMIZE": optimize,
                    },
                    capture_output=True,
                    text=True,
                    check=False,
                )
                assert (process.returncode, process.stdout, process.stderr) == (
                    0, stdout, ""
                ), (path, backend, optimize, process)
    with TemporaryDirectory() as directory:
        alias_probe = Path(directory) / "standard-deviation.flx"
        alias_probe.write_text(
            '<< stats\n<< stat\nxs := [10000000000000000r 10000000000000002r]\n'
            '!^ =>\n    ! print (sd xs, stats.sd xs, stat.sd xs)\n'
        )
        for optimize in ("0", "1"):
            observed = subprocess.check_output(
                [args.flux, alias_probe],
                env={**os.environ, "FLUX_OPTIMIZE": optimize},
                text=True,
            )
            assert observed == "(?1 1.4142135623730951, ?1 1.4142135623730951, ?1 1)\n"
    print(f"{len(expected)} examples × 4 settings matched; Bratu, Hamiltonian, RNG and legacy sd gates passed")


if __name__ == "__main__":
    main()
