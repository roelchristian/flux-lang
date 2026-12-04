"""Checked integration fixtures and shared CLI access for independent oracles."""
from dataclasses import dataclass
from itertools import product
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "benchmarks"))
from harness.common import (concat_lines, dims, expr_program,
                            policy_pair, process_env, run_cli, run_fixture, sha256,
                            tupled, vector)

TIMEOUT_SECONDS = 10


def check_conversions(binary, source, cases, *, prefix, show_raw=False):
    with TemporaryDirectory(prefix=prefix) as directory:
        result = run_fixture(binary, Path(directory) / "oracle.flx", source, text=True)
    if result.returncode:
        raise SystemExit(result.stderr)
    lines = result.stdout.splitlines()
    if len(lines) != len(cases):
        raise SystemExit(f"expected {len(cases)} outputs, got {len(lines)}")
    for (expression, expected, convert), actual in zip(cases, lines):
        value = convert(actual)
        if value != expected:
            raw = f" ({actual!r})" if show_raw else ""
            raise SystemExit(f"{expression}: expected {expected}, got {value}{raw}")


@dataclass(frozen=True)
class Case:
    name: str
    source: str
    stdout: str = ""
    status: int = 0
    diagnostic: tuple = ()
    mode: str = "run-hir"
    limits: tuple = ()


class Result(NamedTuple):
    status: int
    stdout: str
    stderr: str


def location(source, anchor):
    index = source.index(anchor)
    line = source.count("\n", 0, index) + 1
    column = index - source.rfind("\n", 0, index)
    return f"case.flx:{line}:{column}:"


def invoke(binary, case, mode, optimized, *, prepared=None):
    if prepared is None:
        prepared = case.source.encode("ascii"), process_env(
            dict(case.limits, FLUX_OPTIMIZE=str(optimized))
        )
    source_bytes, env = prepared
    with TemporaryDirectory(prefix="flux-equiv-") as directory:
        root = Path(directory).resolve()
        source = root / "case.flx"
        process = run_fixture(binary, source, source_bytes, mode=mode, relative=True, cwd=root,
                              env=env, input=b"", timeout=TIMEOUT_SECONDS)
        diagnostic = process.stderr.decode("utf-8").replace(str(source), source.name)
        return Result(process.returncode, process.stdout.decode("utf-8"), diagnostic)


def check_expected(label, case, result):
    errors = []
    if result.status != case.status:
        errors.append(f"{label}: exit status {result.status}; expected {case.status}")
    # Rust normally writes LF to pipes on all platforms. Permit a Windows
    # newline translation here only; the inter-arm result still compares raw.
    stdout = result.stdout.replace("\r\n", "\n") if os.name == "nt" else result.stdout
    if stdout != case.stdout:
        errors.append(f"{label}: stdout does not equal the independent expectation")
    if not case.diagnostic and result.stderr:
        errors.append(f"{label}: unexpected stderr")
    first_diagnostic = result.stderr.partition("\n")[0]
    for fragment in case.diagnostic:
        if fragment not in first_diagnostic:
            errors.append(f"{label}: missing first diagnostic fragment {fragment!r}")
    return errors


def run_case(arms, case):
    results, errors = {}, []
    modes = (case.mode, "") if case.mode == "run-hir" else (case.mode,)
    reference = reference_label = None
    source_bytes = case.source.encode("ascii")
    # Environment is immutable across arms; limits cannot leak from another case.
    limits = process_env(dict(case.limits))
    environments = [dict(limits, FLUX_OPTIMIZE=str(value)) for value in (0, 1)]
    for mode, (name, binary), optimize in product(modes, arms, (0, 1)):
        label = f"{name}/{mode or 'ordinary'}/opt={optimize}"
        try:
            result = invoke(binary, case, mode, optimize,
                            prepared=(source_bytes, environments[optimize]))
        except (OSError, UnicodeError, subprocess.TimeoutExpired) as error:
            errors.append(f"{label}: could not obtain a valid result: {error}")
            continue
        results[label] = result._asdict()
        errors.extend(check_expected(label, case, result))
        if reference is None:
            reference, reference_label = result, label
        elif result != reference:
            differences = [field for field in ("status", "stdout", "stderr")
                           if getattr(reference, field) != getattr(result, field)]
            errors.append(f"{label} differs from {reference_label}: {', '.join(differences)}")
    return {
        "case": case.name,
        "limits": dict(case.limits),
        "expected": {"status": case.status, "stdout": case.stdout, "diagnostic": case.diagnostic},
        "runs": results,
        "errors": errors,
        **({"source": case.source} if errors else {}),
    }
