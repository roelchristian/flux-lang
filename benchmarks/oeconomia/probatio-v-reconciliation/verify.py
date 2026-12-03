#!/usr/bin/env python3
"""Compare exact reconciliation traces in ordinary and checked-HIR CLI modes."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from oracle import reconciliation

FIXTURE = Path(__file__).resolve().parent

def invoke(binary, args, optimize, cwd):
    return subprocess.run(
        [binary, *args],
        cwd=cwd,
        env={**os.environ, "FLUX_OPTIMIZE": str(optimize), "NO_COLOR": "1"},
        stdin=subprocess.DEVNULL,
        capture_output=True,
        check=False,
        timeout=20,
    )

def assert_success(result, description):
    if result.returncode or result.stderr:
        raise AssertionError(
            (description, result.returncode, result.stdout, result.stderr)
        )

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("flux", type=Path, help="path to the Flux executable")
    parser.add_argument("--expanded-only", action="store_true",
                        help="verify the control on a pre-stack build")
    args = parser.parse_args()
    binary = str(args.flux.resolve())
    expected = reconciliation().encode()
    assert (FIXTURE / "expected.stdout").read_bytes() == expected

    forms = ["expanded"] if args.expanded_only else ["expanded", "canonical"]
    probes = 0
    with tempfile.TemporaryDirectory(prefix="probatio-v-") as tmp:
        for form in forms:
            filename = form + ".flx"
            source = FIXTURE / filename
            (Path(tmp) / filename).write_bytes(source.read_bytes())
            result = invoke(binary, ["check", filename], 0, tmp)
            assert_success(result, f"{form} typecheck")
            assert not result.stdout
            result = invoke(binary, ["hir", filename], 0, tmp)
            assert_success(result, f"{form} checked HIR")
            assert b"HirProgram" in result.stdout

            formatted = invoke(binary, ["fmt", filename], 0, tmp)
            assert_success(formatted, f"{form} formatter")
            formatted_name = f"{form}-formatted.flx"
            (Path(tmp) / formatted_name).write_bytes(formatted.stdout)
            second = invoke(binary, ["fmt", formatted_name], 0, tmp)
            assert_success(second, f"{form} formatter rerun")
            assert second.stdout == formatted.stdout, (form, "formatting is not idempotent")
            for variant in (filename, formatted_name):
                for optimize in (0, 1):
                    for mode in ([], ["run-hir"]):
                        label = (variant, optimize, mode or "source")
                        result = invoke(binary, [*mode, variant], optimize, tmp)
                        assert_success(result, label)
                        assert result.stdout.replace(b"\r\n", b"\n") == expected, label
                        probes += 1
    print(f"{len(forms)} form(s): {probes} exact CLI execution probes agree")

if __name__ == "__main__":
    main()
