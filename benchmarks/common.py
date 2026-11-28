"""Small shared process and measurement helpers for the benchmark scripts."""

import hashlib
import os
from statistics import median
import subprocess
from time import perf_counter_ns


HISTORICAL_FIXTURES = {"FLUX_HISTORICAL_SYNTAX": "1"}


def process_env(overrides=None):
    """Keep host settings, opt in to historical fixtures, and apply explicit overrides."""
    return {
        **{key: value for key, value in os.environ.items() if not key.upper().startswith("FLUX_")},
        **HISTORICAL_FIXTURES,
        **(overrides or {}),
    }


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for chunk in iter(lambda: file.read(64 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def run_cli(binary, *args, **options):
    options.setdefault("env", {**os.environ, **HISTORICAL_FIXTURES})
    return subprocess.run([binary, *args], capture_output=True, **options)


def run_fixture(binary, path, source=None, *, mode="run-hir", relative=False, **options):
    """Run a Flux fixture, optionally writing its exact authored source first.

    The caller still chooses cwd, inherited vs pinned environment, timeout,
    and text/byte streams. A relative invocation is used for stable spans.
    """
    if isinstance(source, bytes):
        path.write_bytes(source)
    elif source is not None:
        path.write_text(source, encoding="ascii")
    return run_cli(binary, *((mode,) if mode else ()), path.name if relative else path, **options)


def policy_pair(binary, path, source, *, overrides=None, **options):
    """Run a print-only fixture in both policies, writing its source only once."""
    overrides = overrides or {}
    env = process_env(overrides)
    for mode in (0, 1):
        yield run_fixture(binary, path, source if mode == 0 else None,
                          env={**env, "FLUX_OPTIMIZE": overrides.get("FLUX_OPTIMIZE", str(mode))},
                          **options)


def timed_cli(binary, *args, **options):
    """Time process startup, captured I/O and exit, not fixture construction or validation."""
    start = perf_counter_ns()
    result = run_cli(binary, *args, **options)
    return result, (perf_counter_ns() - start) / 1e6


def timed_output(binary, *args, expected, quiet=False, **options):
    result, elapsed = timed_cli(binary, *args, **options)
    if result.returncode or result.stdout != expected or (quiet and result.stderr):
        raise RuntimeError(
            f"{binary} {args}: exit {result.returncode}; expected {expected!r}, "
            f"got {result.stdout!r}; stderr: {result.stderr!r}"
        )
    return elapsed


def paired_samples(probes, runs, *, warmup=True):
    """Warm each arm once if requested; alternate the measurement order."""
    if warmup:
        for probe in probes:
            probe()
    samples = [[] for _ in probes]
    indices = range(len(probes))
    for i in range(runs):
        for j in (reversed(indices) if i % 2 else indices):
            samples[j].append(probes[j]())
    return samples


def measurement(samples):
    return {"median_ms": round(median(samples), 3), "samples_ms": [round(x, 3) for x in samples]}


def expr_program(declarations, outputs):
    return declarations + "\n!^{\n" + "".join(f"    ! print {out};\n" for out in outputs) + "};\n"


def vector(items, suffix=""):
    return "[" + " ".join(f"{item}{suffix}" for item in items) + "]"


def concat_lines(*rows):
    return "".join(row + "\n" for row in rows)


def tupled(*items):
    return "(" + ", ".join(map(str, items)) + ")"


def dims(*shape):
    return vector(shape, "n")


def arithmetic_declarations(count, suffix=""):
    return "".join(f"x{i} := + {i}{suffix} (* {i}{suffix} 2{suffix});\n" for i in range(count))
