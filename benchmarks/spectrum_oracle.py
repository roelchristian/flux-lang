#!/usr/bin/env python3
"""Check dense Spectrum against an independent finite-difference operator.

The small grid uses a dense Jacobi rotation oracle. For the opt-in 28x28
grid, a separately implemented banded LDL^T inertia count verifies each
quoted discrete eigenvalue bracket, without NumPy/SciPy. Continuum values
are not acceptance criteria for a finite grid.
"""

import argparse
from math import copysign, fsum, hypot, isfinite, sqrt
from pathlib import Path
from tempfile import TemporaryDirectory

from common import process_env, timed_cli

FIXTURES = Path(__file__).with_name("spectrum")
LARGE = (
    0.977849058805,
    1.796423309010,
    2.093354810682,
    2.606912632540,
    2.890438046502,
    3.194414467541,
)


def geometry(grid):
    extent = grid + 1
    h = 12.0 / extent
    coords = [-6.0 + h * i for i in range(1, extent)]
    inv_h2 = 1.0 / (h * h)
    diagonal = [
        2.0 * inv_h2 + 0.5 * (x * x + y * y) + 0.3 * x * y
        for x in coords
        for y in coords
    ]
    return diagonal, -0.5 * inv_h2


def neighbors(grid, i):
    row, column = divmod(i, grid)
    if row > 0:
        yield i - grid
    if column > 0:
        yield i - 1
    if column + 1 < grid:
        yield i + 1
    if row + 1 < grid:
        yield i + grid


def stencil(grid, diagonal, edge, vector):
    return [
        fsum([diagonal[i] * vector[i], *(edge * vector[j] for j in neighbors(grid, i))])
        for i in range(grid * grid)
    ]


def jacobi_reference(grid):
    """Cyclic rotations, not Householder reduction or Sturm selection."""
    diagonal, edge = geometry(grid)
    n = len(diagonal)
    rows = [[0.0] * n for _ in range(n)]
    for i in range(n):
        rows[i][i] = diagonal[i]
        for j in neighbors(grid, i):
            rows[i][j] = edge
    tolerance = 2e-15 * max(diagonal)
    for _ in range(64):
        peak = 0.0
        for i in range(n):
            for j in range(i + 1, n):
                entry = rows[i][j]
                peak = max(peak, abs(entry))
                if abs(entry) <= tolerance:
                    continue
                a, b = rows[i][i], rows[j][j]
                tau = (b - a) / (2.0 * entry)
                t = copysign(1.0, tau) / (abs(tau) + hypot(1.0, tau))
                c = 1.0 / hypot(1.0, t)
                s = t * c
                for k in range(n):
                    if k not in (i, j):
                        x, y = rows[k][i], rows[k][j]
                        rows[k][i] = rows[i][k] = c * x - s * y
                        rows[k][j] = rows[j][k] = s * x + c * y
                rows[i][i] = a - t * entry
                rows[j][j] = b + t * entry
                rows[i][j] = rows[j][i] = 0.0
        if peak <= tolerance:
            return sorted(rows[i][i] for i in range(n))
    raise RuntimeError("independent Jacobi reference did not converge")


def inertia_below(grid, energy):
    """Sign pivots of H - energy*I using its original finite-difference band."""
    diagonal, edge = geometry(grid)
    pivots = []
    factor = []
    for i, own in enumerate(diagonal):
        start = max(0, i - grid)
        row = []
        adjacent = set(neighbors(grid, i))
        # Store (L_ik, L_ik * d_k). Terms outside the band are zero.
        for j in range(start, i):
            prior = factor[j]
            prior_start = max(0, j - grid)
            entry = edge if j in adjacent else 0.0
            term = entry - fsum(row[k - start][1] * prior[k - prior_start][0]
                                for k in range(start, j))
            row.append((term / pivots[j], term))
        pivot = own - energy - fsum(a * b for a, b in row)
        # A zero/uncertain pivot makes this oracle inconclusive; never count it.
        if not isfinite(pivot) or abs(pivot) < 2e-14:
            raise RuntimeError(f"uncertain independent LDL pivot at energy {energy!r}")
        pivots.append(pivot)
        factor.append(row)
    return sum(value < 0.0 for value in pivots)


def reference(grid):
    if grid != 28:
        return jacobi_reference(grid)[:6]
    for index, expected in enumerate(LARGE):
        delta = 2e-8
        counts = (inertia_below(grid, expected - delta),
                  inertia_below(grid, expected + delta))
        if counts != (index, index + 1):
            raise ValueError(f"eigenvalue {index + 1}: independent inertia gave {counts}")
    return LARGE


def sequence(row, cast=float):
    if not row.startswith("[") or not row.endswith("]"):
        raise ValueError(f"expected a rendered sequence, got {row!r}")
    return [cast(item) for item in row[1:-1].split()]


def validate(grid, stdout, expected, operator):
    rows = stdout.splitlines()
    n = grid * grid
    if len(rows) != (6 if operator else 4) or sequence(rows[0], int) != [6] or sequence(rows[2], int) != [n, 6]:
        raise ValueError(f"expected values [6] and vectors [{n} 6]")
    values = sequence(rows[1])
    cells = sequence(rows[3])
    if len(values) != 6 or len(cells) != n * 6 or not all(map(isfinite, [*values, *cells])):
        raise ValueError("nonfinite or incomplete eigensystem")
    error = max(abs(a - b) for a, b in zip(values, expected, strict=True))
    if values != sorted(values) or error > (2e-8 if grid == 28 else 3e-10):
        raise ValueError(f"eigenvalues {values} do not match {expected} (error {error:.3g})")
    columns = [cells[i::6] for i in range(6)]
    diagonal, edge = geometry(grid)
    bound = max(abs(value) + abs(edge) * len(list(neighbors(grid, i)))
                for i, value in enumerate(diagonal))
    residuals = [
        sqrt(fsum((av - eigenvalue * v) ** 2
                  for av, v in zip(stencil(grid, diagonal, edge, vector), vector, strict=True)))
        for eigenvalue, vector in zip(values, columns, strict=True)
    ]
    residual = max(r / max(1.0, bound + abs(value))
                   for r, value in zip(residuals, values, strict=True))
    iterations = None
    if operator:
        reported = sequence(rows[4])
        if len(reported) != 6 or any(
                not isfinite(r) or r < 0.0 or abs(r - checked) > 3e-11
                for r, checked in zip(reported, residuals, strict=True)):
            raise ValueError("operator residuals do not match the independent stencil")
        iterations = int(rows[5])
        if iterations < 1:
            raise ValueError("expected a positive callback count")
    orthogonality = max(abs(fsum(a * b for a, b in zip(x, y, strict=True)) - (i == j))
                        for i, x in enumerate(columns) for j, y in enumerate(columns))
    if residual > 2e-10 or orthogonality > 2e-9:
        raise ValueError(f"residual {residual:.3g}; orthogonality defect {orthogonality:.3g}")
    return values, error, residual, orthogonality, iterations


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", nargs="?", type=Path)
    parser.add_argument("--full", action="store_true", help="opt into the 784 x 784 dense solve")
    parser.add_argument("--operator", action="store_true", help="check matrix-free Ritz pairs instead of the dense route")
    parser.add_argument("--reference-only", action="store_true", help="check independent references without Flux")
    args = parser.parse_args()
    if not args.reference_only and args.binary is None:
        parser.error("provide a Flux executable, or use --reference-only")
    grid = 28 if args.full else 6
    expected = reference(grid)
    print(f"grid={grid}; independently checked discrete references: "
          + " ".join(f"{value:.12g}" for value in expected))
    if args.reference_only:
        return
    binary = args.binary.resolve(strict=True)
    fixture = "coupled-hamiltonian-operator.flx" if args.operator else "coupled-hamiltonian.flx"
    template = (FIXTURES / fixture).read_text(encoding="ascii")
    assert template.count("grid := 6n") == 1, "expected exactly one grid parameter"
    source = template.replace("grid := 6n", f"grid := {grid}n")
    limits = {}
    if args.full:
        limits |= {"FLUX_MAX_WORK": "4000000000", "FLUX_MAX_NUMERIC_ITERATIONS": "100000"}
        if not args.operator:
            limits["FLUX_MAX_ELEMENTS"] = "700000"
    elif args.operator:
        limits["FLUX_MAX_WORK"] = "20000000"
    if limits:
        print("resource overrides: " + ", ".join(f"{k}={v}" for k, v in limits.items()))
    with TemporaryDirectory(prefix="flux-spectrum-") as folder:
        script = Path(folder) / "hamiltonian.flx"
        script.write_text(source, encoding="ascii")
        for route in ("hir", "vm-opt-in"):
            for policy in ("0", "1"):
                env = process_env({**limits, "FLUX_OPTIMIZE": policy,
                                   "FLUX_REGISTRUM": "1" if route == "vm-opt-in" else "0"})
                cli_args = (script,) if route == "vm-opt-in" else ("run-hir", script)
                output, elapsed = timed_cli(binary, *cli_args, env=env, text=True, timeout=240)
                if output.returncode or output.stderr:
                    raise RuntimeError(f"{route} optimize={policy}: {output.stderr}")
                values, error, residual, orthogonality, iterations = validate(
                    grid, output.stdout, expected, args.operator)
                work = f"; callbacks={iterations}" if iterations is not None else ""
                print(f"{route} optimize={policy}: {elapsed:.0f} ms end-to-end{work}; "
                      f"max value error={error:.3g}; residual={residual:.3g}; "
                      f"orthogonality defect={orthogonality:.3g}; values="
                      + " ".join(f"{value:.12g}" for value in values))


if __name__ == "__main__":
    main()
