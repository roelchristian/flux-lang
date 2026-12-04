#!/usr/bin/env python3
"""Independent closed-form checks for the permanent linear-system workloads."""
import argparse
from fractions import Fraction
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def expectations():
    # Verify Ax=b coordinate by coordinate using exact arithmetic. Strict
    # diagonal dominance gives a unique solution without another LU solver.
    n = 24
    solution = [Fraction(i + 1) for i in range(n)]
    for i in range(n):
        observed = sum((4 if i == j else -1 if abs(i-j) == 1 else 0) * x
                       for j, x in enumerate(solution))
        rhs = 2 if i == 0 else 3*n+1 if i == n-1 else 2*(i+1)
        if observed != rhs:
            raise ValueError("exact system has an incorrect closed-form RHS")
    # For A=2I, the kth all-2k RHS has the all-k solution. Integer products
    # stay below 2**53 and division by two is exact in binary64.
    return {
        "exact-linear-system": f"([{n}], {sum(solution)})\n".encode("ascii"),
        "retained-lu": f"(24, {48 * sum(range(1, 25))})\n".encode("ascii"),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("flux", nargs="?", type=Path,
                        help="also run both optimization policies against the closed forms")
    args = parser.parse_args()
    if args.flux:
        # Isolated Python deliberately omits the script directory from sys.path.
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        from oracle_fixture import policy_pair
    folder = ROOT / "benchmarks/workloads/numerical"
    for name, expected in expectations().items():
        if (folder / "expected" / f"{name}.stdout").read_bytes() != expected:
            raise ValueError(f"{name}: stored output differs from the independent formula")
        if args.flux:
            for result in policy_pair(args.flux.resolve(), folder / f"{name}.flx", None, timeout=60):
                if result.returncode or result.stderr or result.stdout != expected:
                    raise ValueError(f"{name}: {result}")
    print("numerical workload expectations verified")


if __name__ == "__main__":
    main()
