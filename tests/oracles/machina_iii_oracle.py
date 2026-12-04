#!/usr/bin/env python3
"""Verify Machina III output, strict failure order and resource cutoffs.

Use two standalone typed Flux binaries. No timing or RSS is recorded here:
benchmarks/run.py measures paired performance. The selected performance
specimens sample large outputs; this gate compares complete small outputs.
"""

import argparse
from dataclasses import replace
from fractions import Fraction
import json
from pathlib import Path
from random import Random
import sys
from tempfile import TemporaryDirectory

from oracle_fixture import dims, process_env, run_fixture, tupled, vector
from oracle_fixture import Case, invoke, location, run_case

SEED = 0xF1025


def phase_metrics(stderr):
    """Require the current CLI phase/counter schema for this correctness check."""
    phases = {"parse_ns", "resolve_ns", "infer_ns", "elaborate_ns", "eval_ns"}
    required = {"plan_candidates", "plan_fused", "plan_replayed", "work_units", "tracked_peak_bytes"}
    optional = {"tracked_alloc_bytes", "fused_output_cells"}
    timings = {}
    for line in stderr.splitlines():
        key, sep, value = line.partition("\t")
        if not sep or key not in phases | required | optional or key in timings or not value.isdecimal():
            return None
        timings[key] = int(value)
    keys = set(timings)
    if not phases <= keys or (keys - phases and not required <= keys):
        return None
    return timings


def fault(name, source, anchor, stdout, diagnostic):
    return Case(name, source, stdout, 1, ("R0001", location(source, anchor), diagnostic))


def fixed():
    late_producer = """a := form [3n] [1e308r 1e308r 1r]
b := form [3n] [1r 1r 0r]
!^ =>
    ! print "before"
    ! print +/ (/ a b)
    ! print "unreachable"
"""
    # A fused execution must not overflow the sum of the first two cells
    # before the complete, partial producer gets to its later zero divisor.
    yield fault("late-producer-before-early-reducer", late_producer, "(/ a b)", "before\n",
                "division by zero")

    strided = """a := |: (form [2n 2n] [1r 1r 1e308r 1r])
b := |: (form [2n 2n] [1r 0r 1e-308r 1r])
!^ =>
    ! print "before"
    ! print / a b
"""
    # Physical order reaches a zero divisor first; logical order overflows.
    yield fault("logical-nonfinite-before-physical-zero", strided, "/ a b", "before\n",
                "nonfinite")

    operands = """lhs := !^ =>
    ! print "left"
    form [2n] [1e308r 1r]
rhs := !^ =>
    ! print "right"
    form [3n] [1r 2r 3r]
!^ =>
    ! print "before"
    ! print <= (* (^? ! lhs) 2r) (^? ! rhs)
"""
    yield fault("left-producer-before-right-effect", operands, "(* (^? ! lhs)", "before\nleft\n",
                "nonfinite")

    mismatch = """xs:[r] := []
a := form [2n 0n] xs
b := form [3n 1n] [0r 0r 0r]
!^ =>
    ! print "before"
    ! print / a b
"""
    yield fault("zero-volume-shape-first", mismatch, "/ a b", "before\n",
                "incompatible trailing axes")

    legal_empty = """xs:[r] := []
a := form [2n 0n] xs
b := form [1n] [0r]
!^ =>
    x := / a b
    sums := +/ (| (-: a))
    ! print (dim x, # x, dim sums, ,. sums)
"""
    yield Case("zero-volume-makes-no-cell-calls", legal_empty, "([2 0], 0, [2], [0 0])\n")

    rounded = """a := |: (form [3n 2n] [1e16r 1r 1r 1e16r -1e16r -1e16r])
!^ =>
    ! print (dim (+/ (* a 0.5r)), ,. (+/ (* a 0.5r)))
"""
    # The first lane is left-associative and loses its half; the second
    # lane loses it by putting the small value before the enormous value.
    yield Case("ordered-real-reduction-rounded-prefix", rounded, "([2], [0 0])\n")

    signs = """a := form [2n] [-0.0r 0.0r]
b := form [2n] [1r -1r]
!^ =>
    ! print (,. (* (-: a) -1r), ,. (-: (* a -0.0r)), ,. (<= (| a) (| b)))
"""
    yield Case("signed-zero-through-total-stages", signs, "([-0 0], [-0 0], [1b 1b])\n")

    conversions = """a := form [2n] [9007199254740993z 9007199254740995z]
b := form [2n] [9007199254740992r 9007199254740994r]
!^ =>
    ! print ,. (<= (:r a) (| b))
"""
    yield Case("compact-conversion-ordered-nearest-even", conversions, "[1b 0b]\n")

    transcendental = """<< "math"
a := form [2n] [-0.0r 0.0r]
b := form [2n] [0.0r -0.0r]
!^ =>
    ! print (,. (math.sin a), ,. (math.tanh b))
    ! print ,. (<= (math.sin a) (math.cos (math.tanh b)))
"""
    yield Case("two-total-transcendental-branches", transcendental, "([-0 0], [0 -0])\n[1b 1b]\n")

    rank_four = """base := :r (form [2n 1n 3n 2n] (.. 1z 12z))
a := |: base
b := form [1n 2n] [2r 8r]
!^ =>
    mask := <= (| (-: a)) b
    ! print (dim mask, ,. mask)
"""
    # The transposed coordinates correspond to original offsets
    # 6*w + 2*v + u, with w (and RHS limit) in the trailing dimension.
    expected = ("1b" if 6 * w + 2 * v + u + 1 <= (2, 8)[w] else "0b"
                for u in range(2) for v in range(3) for w in range(2))
    yield Case("rank-four-ready-broadcast", rank_four,
               tupled(vector([2, 3, 1, 2]), vector(expected)) + "\n")


def permuted_section(rng, index):
    rows = rng.randrange(5)
    cols = rng.randrange(7)
    cells = [[rng.randint(-9, 9) for _ in range(cols)] for _ in range(rows)]
    # Explicit transpose, including a dimension that may be zero.
    shape = (cols, rows)
    starts = tuple(rng.randint(1, width + 1) for width in shape)
    counts = tuple(rng.randint(0, width + 1) for width in shape)
    if index % 3 == 0:
        # Guarantee meaningful complete-cell outcomes as well as empty views.
        rows, cols = max(2, rows), max(2, cols)
        cells = [[rng.randint(-9, 9) for _ in range(cols)] for _ in range(rows)]
        shape = (cols, rows)
        starts = (1, 2)
        counts = shape
    width, height = (
        min(count, axis + 1 - start) for axis, count, start in zip(shape, counts, starts)
    )
    # The visible shape's final axis is height, not width. Evaluate the same
    # logical coordinates by indexing the original Python nested sequences.
    grid = [
        [cells[starts[1] - 1 + r][starts[0] - 1 + c] for r in range(height)]
        for c in range(width)
    ]
    rhs = [rng.randint(-12, 12) for _ in range(height)]
    expected_bool = [
        "1b" if abs(value) <= Fraction(abs(b), 2) or value >= 2 else "0b"
        for row in grid for value, b in zip(row, rhs)
    ]
    expected_sums = [Fraction(sum(row), -2) for row in grid]
    literals = vector((v for row in cells for v in row), "r")
    source = f"""<< "arr"
xs:[r] := {literals}
ys:[r] := {vector(rhs, "r")}
base := form {dims(rows, cols)} xs
a := arr.sect {dims(*starts)} {dims(*counts)} (|: base)
b := form {dims(height)} ys
!^ =>
    test := || (&& (<= (| (-: a)) (* (| b) 0.5r)) 1b) (~ (< (:r a) 2r))
    sums := +/ (-: (* a 0.5r))
    ! print (dim test, ,. test, dim sums, ,. (:q sums))
"""
    return Case(
        f"logical-layout-{index:02d}", source,
        tupled(vector([width, height]), vector(expected_bool), vector([width]),
               vector(expected_sums)) + "\n",
    )


EFFECTFUL_DAG = """lhs := !^ =>
    ! print "left"
    form [4n] [1r 2r 3r 4r]
rhs := !^ =>
    ! print "right"
    form [4n] [10r 20r 30r 40r]
!^ =>
    ! print "before"
    test := <= (-: (^? ! lhs)) (* (^? ! rhs) 0.5r)
    ! print test
    ! print "after"
"""
EFFECTFUL_OUTPUT = "before\nleft\nright\narray [4] [1b 1b 1b 1b]\nafter\n"

READY_DAG = """a := form [4n] [-0.0r 2r -1r 9r]
b := form [4n] [10r 3r 2r 0r]
!^ =>
    ! print "before"
    test := <= (| (-: a)) (* b 0.5r)
    ! print test
    ! print "after"
"""
READY_OUTPUT = "before\narray [4] [1b 0b 1b 0b]\nafter\n"

READY_REDUCTION = """a := form [2n 3n] [2r 4r 6r 8r 10r 12r]
!^ =>
    ! print "before"
    test := +/ (-: (* a 0.5r))
    ! print test
    ! print "after"
"""
REDUCTION_OUTPUT = "before\narray [2] [-6 -15]\nafter\n"


def cutoff_cases(baseline):
    # Exact span and effects from the baseline, not inferred from the
    # optimizer's result. Cover successes and all prefixes of execution fuel.
    witnesses = (
        Case("effectful-boundary", EFFECTFUL_DAG, EFFECTFUL_OUTPUT),
        Case("ready-dag", READY_DAG, READY_OUTPUT),
        Case("ready-reduction", READY_REDUCTION, REDUCTION_OUTPUT),
    )
    for witness in witnesses:
        for key, cutoffs in [
            ("FLUX_MAX_WORK", range(1, 96)),
            ("FLUX_MAX_DEPTH", range(1, 20)),
        ]:
            for cap in cutoffs:
                case = replace(witness, name=f"{witness.name}-{key.lower()}-{cap}",
                               limits=((key, str(cap)),))
                oracle = invoke(baseline, case, "run-hir", 0)
                if oracle.status == 0:
                    if oracle.stdout != witness.stdout or oracle.stderr:
                        raise RuntimeError(f"bad independent success for {case.name}: {oracle}")
                elif oracle.status != 1 or not oracle.stderr:
                    raise RuntimeError(f"baseline did not produce a controlled failure for {case.name}")
                yield replace(case, status=oracle.status, stdout=oracle.stdout,
                              diagnostic=(oracle.stderr.splitlines()[0],) if oracle.stderr else ())


def memory_caps(binary):
    # Preserve the historical schedule unless its first admission produces
    # one of the known lexical-allocation cutoffs, before any authored effect.
    case = Case("legacy-admission", EFFECTFUL_DAG, EFFECTFUL_OUTPUT,
                limits=(("FLUX_MAX_MEMORY", "128"),))
    result = invoke(binary, case, "run-hir", 1)
    primary = result.stderr.partition("\n")[0]
    anchor, limit, _ = primary.partition(": R0001: tracked runtime memory limit")
    calibrated = {
        "case.flx:3:1": (1408, 512, 640),    # Frame arena, before lexical-map charging.
        "case.flx:1:1": (1408, 1024, 1088),  # Frame arena and lexical bindings.
    }
    if result.status != 1 or result.stdout or not limit or anchor not in calibrated:
        return (128, 136, 16)
    caps = calibrated[anchor]

    # Prove the revised ready-expression cutoff executes the same output but
    # does not admit the fused DAG that a headroom-rich execution can use.
    with TemporaryDirectory(prefix="flux-machina-memory-") as directory:
        script = Path(directory) / "case.flx"
        for cap, fused in ((caps[1], False), (4096, True)):
            result = run_fixture(
                binary, script, READY_DAG if not fused else None, mode="phases",
                text=True, timeout=10, env=process_env({
                    "FLUX_OPTIMIZE": "1", "FLUX_MACHINA_METRICS": "1",
                    "FLUX_MAX_MEMORY": str(cap),
                }),
            )
            counters = phase_metrics(result.stderr)
            if (result.returncode or result.stdout != READY_OUTPUT or not counters
                    or not counters.get("plan_candidates")
                    or bool(counters["plan_fused"]) != fused):
                raise RuntimeError(f"{binary}: cutoff {cap} did not verify fused={fused}: {result}")
    return caps


def check_memory(arms):
    # Compare physical admission of optimized arms; generic boxing does not
    # have to fit. Modern budgets leave room for Phase II lexical admission
    # while still denying the first packed buffer after the original effects.
    cases = (
        Case("tight-physical-fallback", EFFECTFUL_DAG, EFFECTFUL_OUTPUT),
        Case("tight-ready-dag-fallback", READY_DAG, READY_OUTPUT),
        Case("deny-first-packed-buffer", EFFECTFUL_DAG, "before\nleft\n", 1,
             ("R0001", "tracked runtime memory limit")),
    )
    budgets = {binary: memory_caps(binary) for binary in dict.fromkeys(binary for _, binary in arms)}
    for i, case in enumerate(cases):
        for mode in ("run-hir", ""):
            reference = None
            for name, binary in arms:
                cap = budgets[binary][i]
                current = replace(case, limits=(("FLUX_MAX_MEMORY", str(cap)),))
                result = invoke(binary, current, mode, 1)
                first = result.stderr.splitlines()[0] if result.stderr else ""
                if result.status != case.status or result.stdout != case.stdout or (
                    case.diagnostic and not all(fragment in first for fragment in case.diagnostic)
                ) or (not case.diagnostic and first):
                    raise RuntimeError(f"{case.name}, {name}/{mode}: {result}")
                if reference is not None and reference != result:
                    raise RuntimeError(f"{case.name}, {name}/{mode}: {result} differs from {reference}")
                reference = result
    return len(cases) * 2 * len(arms)


def inspect_only(candidate):
    source = """<< "io"
<< "math"
x := :r (form [2n] [1z 2z])
!^ =>
    ! io.write "must-not-exist" "plan executed a program"
    ! print <= (| (-: x)) (* x 0.5r)
    ! print math.sqrt x
"""
    with TemporaryDirectory(prefix="flux-plan-inspection-") as temp:
        root = Path(temp)
        script = root / "inspect.flx"
        completed = run_fixture(candidate, script, source, mode="plan", relative=True,
                                cwd=root, env=process_env(), text=True, timeout=10)
        if completed.returncode or completed.stderr or not completed.stdout.strip():
            raise RuntimeError(f"bad static plan report: {completed}")
        for marker in ("checked HIR; not executed", "candidate: packed numerical DAG",
                       "outside packed DAG eligibility", "view or construction boundary"):
            if marker not in completed.stdout:
                raise RuntimeError(f"plan report did not describe {marker!r}: {completed.stdout}")
        if {path.name for path in root.iterdir()} != {script.name}:
            raise RuntimeError("plan inspection unexpectedly modified files")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--cases", type=int, default=12, help="generated layout cases (0–128)")
    parser.add_argument("--cutoffs", action="store_true", help="sweep work/depth and verify memory admission")
    parser.add_argument("--inspect-plan", action="store_true", help="verify candidate plan does not run actions")
    args = parser.parse_args()
    if not 0 <= args.cases <= 128:
        parser.error("--cases must be between 0 and 128")
    try:
        paths = [args.baseline.resolve(strict=True), args.candidate.resolve(strict=True)]
    except OSError as exc:
        parser.error(str(exc))
    arms = list(zip(("baseline", "candidate"), paths))
    rng = Random(SEED)
    specimens = [*fixed(), *(permuted_section(rng, i) for i in range(args.cases))]
    if args.cutoffs:
        specimens.extend(cutoff_cases(paths[0]))
    outcomes = 0
    for case in specimens:
        result = run_case(arms, case)
        if result["errors"]:
            print(json.dumps(result, indent=2), file=sys.stderr)
            return 1
        outcomes += len(result["runs"])
    if args.cutoffs:
        outcomes += check_memory(arms)
    if args.inspect_plan:
        inspect_only(paths[1])
    print(f"{len(specimens)} Machina III semantic specimens, {outcomes} matching process outcomes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
