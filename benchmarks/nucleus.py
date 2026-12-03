#!/usr/bin/env python3
"""Differential native-kernel parity and paired execution samples for Nucleus."""

import argparse
from dataclasses import dataclass, field
import json
import os
from pathlib import Path
import platform
from statistics import median
import subprocess
from tempfile import TemporaryDirectory

from common import paired_samples, process_env, sha256
from machina_vii import PHASES


@dataclass(frozen=True)
class Workload:
    name: str
    source: str
    # Failure fixtures assert the primary diagnostic, not incidental source excerpts.
    failure: str | None = None
    stdout: str = ""
    limits: dict = field(default_factory=dict)
    route: str | None = None


def check(name, declarations, predicate, route):
    return Workload(
        name,
        f"""{declarations}
! =>
    ? =>
        {predicate} : 0n
        _ : 1n
""",
        route=route,
    )


def workloads():
    n = 8000
    total = n * (n + 1) // 2
    yield check(
        "packed-expression",
        f"""shape(a:array[r]):[n] := dim a
a := :r (form [{n}n] (.. 1z {n}z))
b := + (* a 3r) 2r""",
        f"&& (== (shape b) [{n}n]) (= (?! .: [] (+/ b)) {3 * total + 2 * n}r)",
        None,
    )
    # Keep both the pre-operand fused region and its trivial metadata
    # consumer in HIR; the matrix probe separately proves real VM dispatch.
    yield check(
        "fused-comparison",
        f"""shape(a:array[b]):[n] := dim a
a := :r (form [{n}n] (.. 1z {n}z))
b := <= (-: a) a""",
        f"&& (== (shape b) [{n}n]) "
        f"(&& (?! .: [1n] b) (&& (?! .: [{n // 2}n] b) (?! .: [{n}n] b)))",
        None,
    )

    side = 64
    first = range(1, side + 1)
    last = range(side * (side - 1) + 1, side * side + 1)
    dot = sum(x * y for x, y in zip(first, last))
    last_squares = sum(x * x for x in last)
    yield check(
        "packed-contraction",
        f"""<< arr
multiply(a:array[r], b:array[r]):array[r] := arr.mul a b
a := :r (form [{side}n {side}n] (.. 1z {side * side}z))
gram := multiply a (|: a)""",
        f"&& (== (dim gram) [{side}n {side}n]) "
        f"(&& (= (?! .: [1n {side}n] gram) {dot}r) "
        f"(= (?! .: [{side}n {side}n] gram) {last_squares}r))",
        "nucleus_array_calls",
    )

    yield Workload(
        "dynamic-matrix-shape-failure",
        """<< arr
multiply(a:array[r], b:array[r]):array[r] := arr.mul a b
a := form [2n 2n] [1r 2r 3r 4r]
b := form [3n 1n] [1r 2r 3r]
!^ =>
    ! print "before product"
    ! print dim (multiply a b)
""",
        failure="arr.mul inner dimensions differ",
        stdout="before product\n",
    )

    # Key 0 arrives at slots 3, 6, … in source order. Stable sorting must
    # leave the first three values at slots 3, 6 and 9 after materialisation.
    yield check(
        "deferred-order",
        """<< query
limited(q:query[.{key:z, slot:z}]):#.{key:z, slot:z} := query.run (query.limit 3n q)
samples := #[.{key := % i 3z, slot := i} ; i: .. 1z 6000z]
q := >: .key (query.from samples)
result := .slot (limited q)""",
        "== result [3z 6z 9z]",
        "nucleus_relational_calls",
    )

    yield Workload(
        "deferred-upstream-failure",
        """<< query
rows := #[.{value:=0z}]
keep(r:.{value:z}):b := = (// 1z (.value r)) 1z
terminate(q:query[.{value:z}]):#.{value:z} := query.run (query.limit 0n q)
plan := ?: keep (query.from rows)
!^ =>
    ! print "before query"
    ! print (# (terminate plan))
""",
        failure="division by zero",
        stdout="before query\n",
    )

    # The failed right branch of the dependent generator must remain latent.
    # The same script replayed with a longer demand reaches the fault.
    stream = """<< stream
inc(x:z):z := + x 1z
bad(x:n):stream[z] := stream.repeat (// (:z x) 0z)
choose(x:n):stream[z] := ? (= x 1n) (stream.iterate &inc 8z) (bad x)
plan := stream[y ; x: stream.range 1n 2n, y: choose x]
"""
    yield check(
        "stream-demand",
        stream + """prefix(input:stream[z]):[z] := stream.collect (stream.take 4000n input)
first := prefix plan
again := prefix plan""",
        f"&& (== first again) (&& (= (# first) 4000n) (= (+/ first) {sum(range(8, 4008))}z))",
        "nucleus_stream_calls",
    )

    yield check(
        "stream-capture-escape",
        """<< stream
stage(source:stream[z]):stream[z] := stream.take 3n source
read(source:stream[z]):[z] := stream.collect source
make(seed:z):stream[z] := =>
    advance(x:z):z := + x seed
    stage (stream.iterate &advance seed)
plan := make 8z
first := read plan
again := read plan""",
        "&& (== first [8z 16z 24z]) (== first again)",
        "nucleus_stream_calls",
    )

    # The second generator's callback fails only after two successfully
    # demanded values. The printed marker must survive a fatal failure.
    yield Workload(
        "stream-demand-failure",
        stream.replace("stream.iterate &inc 8z", "[: 2n (stream.iterate &inc 8z)")
        + """prefix(input:stream[z]):[z] := stream.collect (stream.take 3n input)
!^ =>
    ! print "before demand"
    ! print prefix plan
""",
        failure="division by zero",
        stdout="before demand\n",
    )

    contraction = """mapper(x:z, y:z):z := // x y
reducer(x:z, y:z):z := * (* x y) 1000z
!^ =>
    ! print "before contraction"
    ! print reducer/mapper [2z 3z 4z] [1z 1z {last}z]
"""
    # No reducer call may preempt an error in a later mapper invocation.
    for name, last, fault in (
        ("contraction-mapping-failure", 0, "division by zero"),
        ("contraction-reduction-failure", 1, "exact numeric resource bit limit exceeded"),
    ):
        yield Workload(
            name, contraction.format(last=last), failure=fault, stdout="before contraction\n",
            limits={"FLUX_MAX_EXACT_BITS": "10"},
        )


@dataclass(frozen=True)
class Arm:
    binary: Path
    enable_vm: bool = False

    def run(self, path, optimized, mode, limits=None, measured=False):
        overrides = {
            "FLUX_OPTIMIZE": str(optimized),
            "FLUX_REGISTRUM": str(int(self.enable_vm)),
            **(limits or {}),
        }
        if measured:
            overrides["FLUX_MACHINA_METRICS"] = "1"
            overrides["FLUX_EXECUTION_METRICS"] = "1"
        args = [self.binary, *((mode,) if mode else ()), path.name]
        return subprocess.run(
            args, cwd=path.parent, timeout=45, capture_output=True,
            text=True, encoding="utf-8", env=process_env(overrides),
        )

    def identity(self):
        return {
            "version": subprocess.check_output([self.binary, "--version"], text=True).strip(),
            "sha256": sha256(self.binary),
            "registrum": self.enable_vm,
        }


def observe(arm, path, optimized, mode, limits=None):
    run = arm.run(path, optimized, mode, limits)
    return run.returncode, run.stdout, run.stderr


def runtime_fault(stderr, message):
    primary = stderr.partition("\n")[0]
    return "R0001:" in primary and message in primary


def check_outcome(workload, outcome):
    status, stdout, stderr = outcome
    # A failed assertion returns 1 without a runtime diagnostic, unlike an
    # expected fatal error. A crash or a compiler rejection never passes.
    if workload.failure is None:
        valid = status == 0 and not stderr
    else:
        valid = status == 1 and runtime_fault(stderr, workload.failure)
    if not valid or stdout != workload.stdout:
        raise RuntimeError(f"{workload.name} unexpected exit/output/diagnostic: {outcome!r}")


def verify_parity(arms, path, optimized, workload):
    for mode in ("", "run-hir"):
        outcomes = [observe(arm, path, optimized, mode, workload.limits) for arm in arms]
        for outcome in outcomes:
            check_outcome(workload, outcome)
        if outcomes[0] != outcomes[1]:
            raise RuntimeError(f"{workload.name}: parity mismatch in {mode or 'run'}: {outcomes!r}")


def metrics(arm, path, optimized, measured):
    proc = arm.run(path, optimized, "phases", measured=measured)
    counters = {}
    for line in proc.stderr.splitlines():
        key, sep, value = line.partition("\t")
        if not sep or not key.isidentifier() or key in counters or not value.isascii() or not value.isdecimal():
            raise RuntimeError(f"{path.name}: invalid phase row: {line!r}")
        counters[key] = int(value)
    if proc.returncode or proc.stdout or not set(PHASES) <= counters.keys():
        raise RuntimeError(f"{path.name}: phases failed: {proc.returncode}, {proc.stdout!r}, {proc.stderr!r}")
    if ("work_units" in counters) != measured:
        raise RuntimeError(f"{path.name}: expected {'instrumented' if measured else 'unmeasured'} phases")
    return counters


def time_workload(arms, path, optimized, workload, args):
    reference, candidate = (metrics(arm, path, optimized, True) for arm in arms)
    if reference["work_units"] != candidate["work_units"]:
        raise RuntimeError(f"{path.name}: logical work mismatch: {reference}, {candidate}")
    if workload.name == "fused-comparison":
        for label, counters in (("reference", reference), ("candidate", candidate)):
            if (counters.get("fused_output_cells", 0) >= 8000) != bool(optimized):
                raise RuntimeError(f"{path.name}: {label} did not exercise expected fused path")
    if args.require_native:
        routes = ("nucleus_array_calls", "nucleus_stream_calls", "nucleus_relational_calls")
        if any(reference.get(route, 0) for route in routes):
            raise RuntimeError(f"{path.name}: reference arm unexpectedly activated the VM")
        if workload.route is None:
            if any(candidate.get(route, 0) for route in routes):
                raise RuntimeError(f"{path.name}: dedicated packed HIR fallback unexpectedly entered the VM")
        elif candidate.get(workload.route, 0) < 1:
            raise RuntimeError(f"{path.name}: no execution of {workload.route}")
        if workload.name == "packed-contraction":
            # This source executes only one matrix product. Both independent
            # counters must attest that its VM dispatch reached the packed path.
            if candidate.get("nucleus_array_calls") != 1 or candidate.get("packed_matrix_products", 0) != optimized:
                raise RuntimeError(f"{path.name}: unexpected packed matrix activation")

    admission = []
    # Check a pinned work limit directly, outside the measurements, at the
    # admitted threshold and immediately below it.
    for budget in (reference["work_units"], max(1, reference["work_units"] - 1)):
        outcomes = [
            observe(arm, path, optimized, "run-hir", {"FLUX_MAX_WORK": str(budget)})
            for arm in arms
        ]
        if outcomes[0] != outcomes[1]:
            raise RuntimeError(f"{path.name}: work admission mismatch at {budget}: {outcomes!r}")
        status, stdout, stderr = outcomes[0]
        if budget == reference["work_units"]:
            check_outcome(workload, outcomes[0])
        elif status != 1 or stdout or not runtime_fault(stderr, "prototype execution limit exhausted"):
            raise RuntimeError(f"{path.name}: expected a work-budget fault at {budget}: {outcomes[0]!r}")
        admission.append({"budget": budget, "exit_status": status})

    samples = paired_samples(
        [lambda arm=arm: metrics(arm, path, optimized, False) for arm in arms], args.runs,
    )
    reports = []
    for observed, measurements in zip((reference, candidate), samples):
        reports.append({
            "counters": {key: value for key, value in observed.items() if key not in PHASES},
            "phase_medians_ns": {key: median(row[key] for row in measurements) for key in PHASES},
            "eval_samples_ns": [row["eval_ns"] for row in measurements],
        })
    ratio = reports[1]["phase_medians_ns"]["eval_ns"] / reports[0]["phase_medians_ns"]["eval_ns"]
    gate = args.max_slowdown is not None and optimized and workload.name in (
        "packed-expression", "packed-contraction", "fused-comparison",
    )
    return {
        "reference": reports[0], "candidate": reports[1],
        "candidate_over_reference_eval": ratio, "work_admission": admission,
        "throughput_gate_passed": ratio <= 1 + args.max_slowdown / 100 if gate else None,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--candidate-registrum", action="store_true")
    parser.add_argument("--require-native", action="store_true",
                        help="require positive per-family VM-to-native dispatch counters")
    parser.add_argument("--max-slowdown", type=float, metavar="PERCENT",
                        help="fail the optimized packed/fused gate above this paired slowdown")
    parser.add_argument("--runs", type=int, default=11)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    if args.max_slowdown is not None and (
        not 0 <= args.max_slowdown < float("inf") or args.runs < 11 or not args.require_native
    ):
        parser.error("--max-slowdown requires a nonnegative finite value, at least 11 runs and --require-native")

    arms = (Arm(args.reference.resolve()), Arm(args.candidate.resolve(), args.candidate_registrum))
    report = {
        "platform": platform.platform(), "paired_runs": args.runs,
        "reference": arms[0].identity(), "candidate": arms[1].identity(),
        "required_native_dispatch": args.require_native, "workloads": [],
        "starting_load_average": os.getloadavg() if hasattr(os, "getloadavg") else None,
    }
    with TemporaryDirectory(prefix="nucleus-") as directory:
        for workload in workloads():
            path = Path(directory, workload.name + ".flx")
            path.write_text(workload.source, encoding="ascii")
            for optimized in (0, 1):
                verify_parity(arms, path, optimized, workload)
                row = {
                    "name": workload.name, "source_sha256": sha256(path),
                    "optimized": bool(optimized), "expected_diagnostic": workload.failure,
                }
                if workload.failure is None:
                    row.update(time_workload(arms, path, optimized, workload, args))
                report["workloads"].append(row)
    report["ending_load_average"] = os.getloadavg() if hasattr(os, "getloadavg") else None
    print(json.dumps(report, indent=2))
    regressions = [row["name"] for row in report["workloads"] if row.get("throughput_gate_passed") is False]
    if regressions:
        raise SystemExit("paired throughput gate exceeded: " + ", ".join(regressions))


if __name__ == "__main__":
    main()
