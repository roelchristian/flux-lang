"""Shared process checks for independently generated conversion specimens."""
from pathlib import Path
from tempfile import TemporaryDirectory

from common import run_cli


def check_conversions(binary, source, cases, *, prefix, show_raw=False):
    with TemporaryDirectory(prefix=prefix) as directory:
        path = Path(directory) / "oracle.flx"
        path.write_text(source, encoding="ascii")
        result = run_cli(binary, "run-hir", path, text=True, check=False)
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
