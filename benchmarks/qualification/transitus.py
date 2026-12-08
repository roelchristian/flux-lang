#!/usr/bin/env python3
"""Compare the matched HIR oracle and a possible production VM. Fail closed on cutover."""

import argparse
from dataclasses import dataclass, field, replace
import json
import os
from pathlib import Path
import platform
import re
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import perf_counter_ns

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from harness.common import paired_samples, process_env, run_cli, sha256
from numerical import workloads

BENCH = Path(__file__).resolve().parents[1]
ROOT = BENCH.parent
CORPUS = Path(__file__).resolve().parent / "transitus"
CLOSED_ROOT = BENCH / "transitus" / "closed-root.flx"
ORACLE = "a507ce80dda58cb3b24b459bd1ca180fdb25e5f6"
PHASES = ("parse_ns", "resolve_ns", "infer_ns", "elaborate_ns", "eval_ns")
STRUCTURE_OUTPUT = b"[2 2]\n[19 22 43 50]\n"
PACKED = {
    "packed-expression": ("dense_vm_native_dispatch",),
    "fused-comparison": ("dense_vm_native_dispatch",),
    "packed-contraction": ("dense_vm_native_dispatch",),
}
MAX_RATIO = 1.10
COUNTS = ("image_entries", "vm_instructions", "hir_eval_entries", "hir_fallback_entries",
          "hir_root_action_entries", "unsupported_entries")
FORBIDDEN = COUNTS[2:]
# Schema 2 observes HIR dispatch; the qualification candidate must also
# attest entry to the recursive evaluator, including VM islands reached
# before a HIR node dispatch. A legacy audit cannot imply this count is zero.
REFERENCE_BOUNDARY = "reference_eval_entries"
REFERENCE_REFUSALS = "reference_reentries_refused"
REFERENCE_MODE = "reference_audit"
REFERENCE_ENV = "FLUX_BACKEND_AUDIT_REFERENCE"
MAX_AUDIT_BYTES = 256 * 1024
EXECUTION_COUNTS = {"cli": 1, "phases": 1, "profile": 1, "repl": 2, "embedding": 5}
# This census sizes what must be independently reviewed; dynamic samples cannot
# certify all admitted instruction/type/evidence classes. See TRANSITUS.md.
CENSUS = {"hir_nodes", "types_and_evidence", "scalar_ops", "native_operations",
          "callbacks", "effects_and_control", "entry_points", "production_reachability"}


@dataclass(frozen=True)
class Witness:
    name: str
    positive: tuple[str, ...] = ()
    exact: tuple[tuple[str, int], ...] = ()
    startup: tuple[tuple[str, int], ...] = ()


def packed_startup_witness(case, policy):
    if case not in ("packed-expression", "fused-comparison"):
        return {}
    comparison = policy if case == "fused-comparison" else 0
    return {"initializers_entered": 2, "initializers_returned": 2,
            "initializers_published": 2, "numeric_calls": 5,
            "packed_range_forms": policy, "ready_compare_attempted": comparison,
            "ready_compare_committed": comparison, "ready_compare_replayed": 0}


def packed_witness(name, policy):
    paths = PACKED[name]
    if name == "packed-contraction" and policy == 1:
        paths += ("packed_matrix_completed",)
    return Witness(name, paths, startup=tuple(packed_startup_witness(name, policy).items()))


@dataclass(frozen=True)
class Case:
    name: str
    args: tuple
    stdout: bytes
    diagnostics: tuple = ()
    stdin: bytes = b""
    env: dict = field(default_factory=dict)
    paths: tuple = ("scalar",)
    route: str | None = "cli"
    status: int = 0
    witnesses: tuple[Witness, ...] = ()


def script(name, stdout, *, case=None, errors=(), stdin=b"", env=None, paths=("scalar",), witnesses=()):
    return Case(case or name, (str(CORPUS / (name + ".flx")),), stdout, errors, stdin,
                env or {}, paths, status=int(bool(errors)), witnesses=witnesses)


def corpus_cases():
    yield Case("closed-root", (str(CLOSED_ROOT),), b"", status=42,
               paths=("root_action_constructed", "root_action_forced", "scalar"))
    yield Case("root-locals", (str(CORPUS / "root-locals.flx"),), b"", status=42,
               paths=("root_action_constructed", "root_action_forced", "root_local_binds", "scalar"))
    yield Case("root-branch", (str(CORPUS / "root-branch.flx"),), b"", status=42,
               paths=("root_action_constructed", "root_action_forced", "root_local_binds", "scalar"))
    yield Case("ordinary-suspension", (str(CORPUS / "ordinary-suspension.flx"),), b"", status=42,
               paths=("root_action_constructed", "root_action_forced", "nested_action_constructed",
                      "nested_action_entered", "nested_action_returned", "scalar"))
    yield Case("root-recovery", (str(CORPUS / "root-recovery.flx"),), b"", status=42,
               paths=("root_action_constructed", "root_action_forced", "root_local_binds",
                      "selected_recovery_arm_body", "scalar"))
    yield script("controller", b"(270, 28)\n2.300\n9223372036854775808\n",
                 paths=("scalar", "direct_call", "tail_transfer"))
    yield script("controller", b"", case="fuel", env={"FLUX_MAX_WORK": "24"},
                 errors=(b"controller.flx:3:9:", b"execution limit exhausted"),
                 paths=(), witnesses=(Witness("fuel before tail transfer", ("scalar", "direct_call"),
                                              (("tail_transfer", 0),)),))
    yield script("controller", b"", case="fuel-after-transfer", env={"FLUX_MAX_WORK": "25"},
                 errors=(b"controller.flx:1:23:", b"execution limit exhausted"),
                 paths=(), witnesses=(Witness("fuel after one tail transfer", ("scalar", "direct_call"),
                                              (("tail_transfer", 1),)),))
    yield script("controller", b"", case="output-budget", env={"FLUX_MAX_OUTPUT_BYTES": "5"},
                 errors=(b"controller.flx:6:5:", b"output byte limit exceeded"),
                 paths=("scalar", "host_force"))
    yield script("exact-limit", b"before\n", errors=(b"exact-limit.flx:3:16:", b"bit limit"),
                 env={"FLUX_MAX_EXACT_BITS": "6"}, paths=("scalar", "host_force"))
    yield script("exact-order", b"0\n", env={"FLUX_MAX_EXACT_BITS": "6"})
    yield script("closures", b"[8 11 16]\n",
                 paths=("closure_capture", "indirect_call", "native_callback"))
    yield script("evidence", b"?1 42\n[2 3 4]\n",
                 paths=("contextual_evidence", "native_callback"))
    yield script("structure", STRUCTURE_OUTPUT,
                 paths=("shape_guard", "native_kernel"))
    yield script("shape-fault", b"entered\n",
                 errors=(b"shape-fault.flx:8:13:", b"array argument 1 axis 1 dimension mismatch"),
                 paths=("shape_guard", "indirect_call"))
    yield script("ordered", b"(alpha, ?1 beta)\n(empty, exact, false prefix, two true, other)\n",
                 stdin=b"alpha\nbeta\n", paths=("pattern_match", "host_force"))
    yield script("boundaries", b"(ok 20, ok 11)\n",
                 paths=(), witnesses=(Witness("direct typed raise and recovery",
                                              ("root_action_constructed", "typed_raise", "selected_recovery_arm_body"),
                                              (("suspend", 0), ("typed_propagation", 0))),))
    yield script("boundaries-owned", b"20\nok 10\n",
                 paths=("suspend", "nested_action_entered", "nested_action_returned", "typed_raise",
                        "typed_propagation", "selected_recovery_arm_body", "pattern_match"))
    yield Case("match-scalar", (str(ROOT / "tests/fixtures/effects/continuatio/match_scalar.flx"),), b"(7, 10, 18)\n",
               paths=("pattern_match", "selected_match_arm_body"))
    yield Case("recover-fatal", (str(ROOT / "tests/fixtures/effects/continuatio/recover_fatal.flx"),), b"before\n",
               diagnostics=(b"recover_fatal.flx:5:5:", b"division by zero"),
               paths=(), status=1, witnesses=(Witness("fatal fault bypasses typed recovery",
                   ("direct_call", "host_force"),
                   (("typed_raise", 0), ("typed_propagation", 0), ("selected_recovery_arm_body", 0))),))
    yield script("provenance", b"before\n",
                 errors=(b"provenance.flx:5:5:", b"R0101:", b"provenance.flx:8:5:",
                         b"provenance.flx:13:9:"),
                 paths=("typed_propagation", "host_force"))
    yield script("fold", b"(123456, 77)\n",
                 paths=("native_callback", "indirect_call", "strict_fold_vm_returns"))
    yield script("fold_first_failure", b"before\n",
                 errors=(b"fold_first_failure.flx:2:16:", b"division by zero"),
                 paths=("native_callback",))
    yield script("fold_second_failure", b"before\n",
                 errors=(b"fold_second_failure.flx:3:12:", b"division by zero"),
                 paths=("native_callback",))
    yield script("finalization", b"suspended\nwork\ncleanup\nok 19\nwork\ncleanup\n"
                 b"err primary_failed primary\nwork\ncleanup\nerr cleanup_failed 11\n"
                 b"work\ncleanup\nerr both_failed primary err 11\n"
                 b"work\ncleanup\nerr both_failed primary err 11\n",
                 paths=("suspend", "host_force", "finalize"))
    for kind, paths in (
        ("stream", ("stream_pull", "native_callback")),
        ("reconciliation", ("relational_kernel", "native_callback")),
    ):
        corpus = BENCH / "workloads" / "composite"
        name = "streaming" if kind == "stream" else "reconciliation"
        yield Case(kind, (str(corpus / f"{name}.flx"),),
                   (corpus / "expected" / f"{name}.stdout").read_bytes(), paths=paths)
    session = (CORPUS / "session.txt").read_bytes()
    yield Case("repl-session", ("repl",), b"z\n42 : z\n3 : z\n",
               diagnostics=(b"<repl>:1:15:", b"`;` is reserved"),
               stdin=session, route="repl", paths=(),
               witnesses=(
                   Witness("first expression after :type", ("direct_call",)),
                   Witness("second expression after rejected declaration", ("direct_call",)),
               ))
    yield Case("check-does-not-execute", ("check", str(CORPUS / "controller.flx")),
               b"", paths=(), route=None)
    yield Case("repl-type-does-not-execute", ("repl",), b"z\n",
               stdin=b"".join(session.splitlines(keepends=True)[:2]) + b":quit\n",
               paths=(), route=None)


def embedding_case():
    # This order is the executable observation order in transitus/probe.rs.
    # The final forged HIR admission is non-executing and must not add a row.
    return Case(
        "embedding", (),
        b"embedding: source, prepared, admitted, authority, replay, cancel, malformed HIR\n",
        route="embedding", paths=(), witnesses=(
            Witness("source API", ("source_api", "host_force")),
            Witness("prepared, unforced host suspension", ("prepared_api",), (("host_force", 0),)),
            Witness("prepared, denied grant", ("prepared_api", "authority_guard")),
            Witness("admitted HIR, ordered replay", ("admitted_api", "host_force", "authority_guard")),
            Witness("prepared, cancellation", ("prepared_api", "host_force", "cancel")),
        ),
    )


def invocation(binary, args):
    """Select candidate VM explicitly while preserving the real ingress."""
    prefix = list(binary) if isinstance(binary, (list, tuple)) else [binary]
    return [*prefix, *args]


def process(binary, args, env, stdin=b""):
    command = invocation(binary, args)
    return run_cli(command[0], *command[1:], input=stdin, env=env, timeout=30)


def fingerprint(result):
    return result.returncode, result.stdout, result.stderr


def golden(case, result):
    if (result.returncode != case.status or result.stdout != case.stdout
            or bool(case.diagnostics) != bool(result.stderr)
            or any(fragment not in result.stderr for fragment in case.diagnostics)):
        raise ValueError(f"{case.name} golden mismatch: {fingerprint(result)!r}")


def unique_pairs(pairs):
    result = {}
    for name, value in pairs:
        if name in result:
            raise ValueError(f"duplicate backend audit key: {name}")
        result[name] = value
    return result


def reject_constant(value):
    raise ValueError(f"non-JSON audit value: {value}")


def read_audit(file, route, paths, *, strict=True, witnesses=(), include_records=False):
    if route is None:
        if paths or witnesses:
            raise ValueError("non-executing probe must not require runtime witnesses")
        if file.exists() or file.is_symlink():
            raise ValueError("non-executing probe produced a backend audit")
        return {"executions": 0, "paths": {}, "counts": dict.fromkeys(COUNTS, 0), "backends": {}}
    if file.is_symlink() or not file.is_file():
        raise ValueError("candidate produced no regular independent backend audit")
    with file.open("rb") as source:
        raw = source.read(MAX_AUDIT_BYTES + 1)
    if not raw.endswith(b"\n") or len(raw) > MAX_AUDIT_BYTES:
        raise ValueError("empty, incomplete or oversized backend audit")
    lines = raw[:-1].split(b"\n")
    expected = EXECUTION_COUNTS[route]
    if len(lines) != expected:
        raise ValueError(f"expected {expected} execution records, got {len(lines)}")
    if witnesses and len(witnesses) != expected:
        raise ValueError(f"expected {expected} per-execution witness contracts for {route}")
    if strict and ((expected > 1 and not witnesses) or (witnesses and paths)):
        raise ValueError("strict audits require unambiguous per-execution, not pooled, witnesses")
    total = {}
    counts = dict.fromkeys(COUNTS, 0)
    if strict:
        counts[REFERENCE_BOUNDARY] = 0
    backends = {}
    records = []
    contracts = []
    for i, line in enumerate(lines):
        witness = witnesses[i] if witnesses else Witness("execution", paths)
        try:
            row = json.loads(line.decode("utf-8"), object_pairs_hook=unique_pairs,
                             parse_constant=reject_constant)
            events, backend = validate_audit_row(row, route, witness, strict)
        except ValueError as error:
            raise ValueError(f"execution {i + 1} ({witness.name}): {error}") from error
        for key, count in events.items():
            total[key] = total.get(key, 0) + count
        for key in counts:
            counts[key] += row[key]
        backends[backend] = backends.get(backend, 0) + 1
        if include_records or strict:
            records.append(row)
        if strict:
            contract = {"scenario": witness.name, "positive": witness.positive,
                        "exact": dict(witness.exact)}
            if witness.startup:
                contract["startup"] = dict(witness.startup)
            contracts.append(contract)
    result = {"executions": len(lines), "paths": total, "counts": counts, "backends": backends}
    if include_records or strict:
        result["records"] = records
    if strict:
        result["witness_contracts"] = contracts
    return result


def validate_audit_row(row, route, witness, strict):
    if (type(row) is not dict or type(row.get("schema")) is not int
            or row["schema"] != 2 or row.get("route") != route):
        raise ValueError("wrong audit schema or route")
    if any(type(row.get(name)) is not int or row[name] < 0 for name in COUNTS):
        raise ValueError("invalid audit counters")
    if row["hir_fallback_entries"] > row["hir_eval_entries"]:
        raise ValueError("fallback entered without a recorded HIR dispatch")
    if row["vm_instructions"] and not row["image_entries"]:
        raise ValueError("VM instruction recorded without an image entry")
    static_unsupported, _ = unsupported_breakdown(row, required=strict)
    if row["image_entries"] and static_unsupported:
        raise ValueError("image execution recorded after all lowering declined")
    hir = row["hir_eval_entries"] or row["hir_root_action_entries"]
    vm = row["vm_instructions"]
    backend = ("mixed" if vm else "hir") if hir else ("vm" if vm else "none")
    if row.get("backend") != backend:
        raise ValueError("audit backend contradicts observed execution")
    if strict and (backend != "vm" or any(row[name] for name in FORBIDDEN)):
        raise ValueError("execution is not VM-only: HIR dispatch, root driver, fallback or decline")
    boundary = row.get(REFERENCE_BOUNDARY)
    if (strict or REFERENCE_BOUNDARY in row) and (type(boundary) is not int or boundary < 0):
        raise ValueError(f"missing or invalid {REFERENCE_BOUNDARY} boundary count")
    if strict:
        if row.get(REFERENCE_MODE) != "strict":
            raise ValueError("missing strict reference audit attestation")
        refusals = row.get(REFERENCE_REFUSALS)
        if type(refusals) is not int or refusals < 0 or refusals > boundary:
            raise ValueError(f"missing or invalid {REFERENCE_REFUSALS} boundary count")
        if boundary:
            raise ValueError("execution entered the reference evaluator before node dispatch")
    events = row.get("paths")
    if (type(events) is not dict or any(type(n) is not int or n < 0 for n in events.values())
            or events.get("scalar") != vm):
        raise ValueError("missing or inconsistent scalar dispatch witness, or invalid feature census")
    if strict:
        for name in witness.positive:
            if events.get(name, 0) == 0:
                raise ValueError(f"missing positive {name} witness")
        for name, count in witness.exact:
            # An absent zero is unmeasured, not proof that the operation did not run.
            if events.get(name) != count:
                raise ValueError(f"expected exactly {count} {name} witnesses")
        validate_startup_witness(row, witness.startup)
    return events, backend


def validate_startup_witness(row, expected):
    if expected:
        observed = row.get("startup")
        if not isinstance(observed, dict):
            raise ValueError("missing strict startup witness")
        for key, count in expected:
            if type(observed.get(key)) is not int or observed[key] != count:
                raise ValueError(f"expected exactly {count} startup.{key} witnesses")


def unsupported_breakdown(row, *, required=False):
    """Reconcile ingress and typed runtime route refusals, never error text."""
    names = ("static_unsupported_entries", "runtime_unsupported_entries")
    if not required and not any(name in row for name in names):
        return row["unsupported_entries"], 0
    static, runtime = (row.get(name) for name in names)
    if (type(static) is not int or static not in (0, 1)
            or type(runtime) is not int or runtime < 0
            or row["unsupported_entries"] != static + runtime
            or runtime and (not row.get("image_entries") or not row.get("vm_instructions"))):
        raise ValueError("missing or inconsistent static/runtime unsupported breakdown")
    return static, runtime



def validate_reference_trace(row, *, require_complete=True):
    """Validate an optional v1 attribution extension without changing schema 2."""
    trace = row.get("reference_trace")
    if type(trace) is not dict:
        raise ValueError("missing reference trace evidence")
    if type(trace.get("version")) is not int or trace["version"] != 1:
        raise ValueError("unsupported reference trace version")

    def uint(obj, name):
        val = obj.get(name)
        if type(val) is not int or val < 0:
            raise ValueError(f"invalid reference trace {name}")
        return val

    def label(obj, name):
        val = obj.get(name)
        if not isinstance(val, str) or not val:
            raise ValueError(f"missing reference trace {name}")
        return val

    limit, recorded, dropped = (uint(trace, name) for name in ("limit", "recorded", "dropped"))
    total = uint(row, REFERENCE_BOUNDARY)
    dispatches = uint(row, "hir_eval_entries")
    refusals = uint(row, REFERENCE_REFUSALS)
    mode = row.get(REFERENCE_MODE)
    if mode not in ("strict", "observe") or refusals > total or (mode == "observe" and refusals):
        raise ValueError("invalid reference trace audit mode/refusal counts")
    entries = trace.get("entries")
    allocation_failed = trace.get("allocation_failed")
    complete = trace.get("complete")
    if (not 1 <= limit <= 256 or type(entries) is not list or type(complete) is not bool
            or type(allocation_failed) is not bool or len(entries) != recorded
            or recorded + dropped != total
            or recorded != (0 if allocation_failed else min(total, limit))
            or complete != (not allocation_failed and dropped == 0)):
        raise ValueError("reference trace totals do not reconcile with schema-2 counters")

    phases = {"expression", "eager_initialization", "root_construction", "root_force",
              "operand_preparation", "callback_execution", "result_settlement", "finalization"}
    recorded_dispatches = recorded_refusals = 0
    for number, entry in enumerate(entries, 1):
        if type(entry) is not dict or uint(entry, "number") != number:
            raise ValueError("reference trace order is not a contiguous execution prefix")
        if "parent" not in entry:
            raise ValueError("missing reference trace parent")
        parent = entry["parent"]
        if parent is not None and (type(parent) is not int or not 1 <= parent < number):
            raise ValueError("reference trace parent does not precede its child")
        for name in ("expr_id", "syntax_id"):
            uint(entry, name)
        if uint(entry, "start") > uint(entry, "end"):
            raise ValueError("reversed reference trace span")
        for name in ("family", "origin", "continuation"):
            label(entry, name)
        if not all(label(entry, name) in phases for name in ("stage", "phase")):
            raise ValueError("unknown reference trace phase")
        owner = entry.get("owner")
        refused = entry.get("refused")
        machine = entry.get("machine")
        if (owner not in ("hir", "vm") or type(refused) is not bool
                or refused != (mode == "strict" and owner == "vm")
                or "machine" not in entry
                or (type(machine) is not dict if owner == "vm" else machine is not None)):
            raise ValueError("inconsistent reference trace owner, machine or refusal")
        if machine is not None:
            for key in ("function", "pc", "expr_id"):
                uint(machine, key)
            for key in ("instruction", "continuation"):
                label(machine, key)
        n = uint(entry, "hir_dispatches")
        reason = entry.get("first_reference_reason")
        if (n and reason not in ("reference_selected", "no_executable_image", "no_eligible_edge")
                or not n and reason is not None):
            raise ValueError("reference trace dispatch reason contradicts actual dispatch")
        delegate = entry.get("delegate")
        if delegate is not None:
            if type(delegate) is not dict:
                raise ValueError("invalid reference trace delegation")
            for key in ("function", "expr_id"):
                uint(delegate, key)
            label(delegate, "origin")
        if refused and (n or delegate is not None):
            raise ValueError("strict reference trace refusal executed HIR or delegated")
        recorded_dispatches += n
        recorded_refusals += refused
    if (recorded_refusals > refusals or recorded_dispatches > dispatches
            or complete and (recorded_dispatches != dispatches or recorded_refusals != refusals)):
        raise ValueError("reference trace events do not reconcile with schema-2 counters")
    if require_complete and not complete:
        why = "allocation failed" if allocation_failed else f"{dropped} entries omitted by limit"
        raise ValueError(f"reference trace evidence incomplete: {why}")
    return entries

def audit_settings(settings, proof, *, strict):
    # Preview continues to request the legacy schema-2 record. Strict mode is
    # only active during the separately checked instrumented execution.
    env = {**settings, "FLUX_BACKEND_AUDIT": str(proof)}
    if strict:
        env[REFERENCE_ENV] = "strict"
    else:
        env.pop(REFERENCE_ENV, None)
    return env


def compare(case, reference, candidate, optimize, *, baseline, switches, proof=None, strict=True):
    if proof is not None and (proof.exists() or proof.is_symlink()):
        raise ValueError(f"{case.name} refusing stale backend audit")
    settings = {**case.env, "FLUX_OPTIMIZE": str(optimize), "NO_COLOR": "1"}
    ref_env = process_env({**settings, **baseline})
    cand_env = process_env({**settings, **switches})
    ref = process(reference, case.args, ref_env, case.stdin)
    cand = process(candidate, case.args, cand_env, case.stdin)
    golden(case, ref)
    golden(case, cand)
    if fingerprint(ref) != fingerprint(cand):
        raise ValueError(f"{case.name} backend mismatch: {fingerprint(ref)!r} vs "
                         f"{fingerprint(cand)!r}")
    if proof is None:
        return None
    audited = process(candidate, case.args, audit_settings(cand_env, proof, strict=strict), case.stdin)
    if fingerprint(audited) != fingerprint(cand):
        raise ValueError(f"{case.name} audit changed the observation")
    name = case.name.removesuffix("-checked")
    if name in PACKED:
        return read_audit(proof, case.route, (), strict=strict,
                          witnesses=(packed_witness(name, optimize),))
    return read_audit(proof, case.route, case.paths, strict=strict, witnesses=case.witnesses)


def measure(binary, path, env, *, vm=False):
    # Share the qualified native launcher with Programme C. It reports the
    # direct child's high water mark without inheriting this Python process's
    # pre-exec RSS. Provider discovery is excluded from the timing window.
    from transitus_capture import linux_child_rss, rss_provider
    if rss_provider() is None:
        raise ValueError("per-child peak RSS not supported by this host")
    start = perf_counter_ns()
    result, peak_bytes = linux_child_rss(invocation(binary, ("phases", path)), env=env, timeout=30, input=b"")
    elapsed = perf_counter_ns() - start
    err = result.stderr
    if result.returncode or result.stdout:
        raise ValueError(f"{path.name} invalid silent phase sample: {err!r}")
    if not all(re.fullmatch(rb"\w+\t[0-9]+", line) for line in err.splitlines()):
        raise ValueError(f"{path.name} invalid phase data: {err!r}")
    phases = dict((k.decode("ascii"), int(v)) for k, v in
                  (line.split(b"\t") for line in err.splitlines()))
    if not set(PHASES).issubset(phases) or not all(phases[k] > 0 for k in PHASES):
        raise ValueError(f"{path.name} missing or empty phase data: {err!r}")
    return {**{k: phases[k] for k in PHASES}, "peak_rss_kib": peak_bytes // 1024,
            "wall_ns": elapsed}


def perf_report(reference, candidate, root, runs, switches, baseline, *, strict):
    result = []
    for workload in workloads():
        name, source = workload.name, workload.source
        if name not in PACKED:
            continue
        path = root / f"{name}.flx"
        path.write_text(source, encoding="ascii")
        envs = [process_env({"FLUX_OPTIMIZE": "1", **overrides}) for overrides in (baseline, switches)]
        for binary, env in zip((reference, candidate), envs):
            run = process(binary, (path,), env)
            if fingerprint(run) != (0, b"", b""):
                raise ValueError(f"{name} failed its independent numeric assertion: {fingerprint(run)!r}")
        if strict:
            expected = (packed_witness(name, 1),)
            proof = root / f"{name}.jsonl"
            phase_proof = root / f"{name}-phases.jsonl"
            if any(file.exists() or file.is_symlink() for file in (proof, phase_proof)):
                raise ValueError(f"{name} refusing stale packed backend audit")
            audited = process(candidate, (path,), audit_settings(envs[1], proof, strict=True))
            if fingerprint(audited) != (0, b"", b""):
                raise ValueError(f"{name} audit affected its numerical assertion")
            read_audit(proof, "cli", (), witnesses=expected)
            measure(candidate, path, audit_settings(envs[1], phase_proof, strict=True), vm=True)
            read_audit(phase_proof, "phases", (), witnesses=expected)
        a, b = paired_samples(
            [lambda: measure(reference, path, envs[0]),
             lambda: measure(candidate, path, envs[1], vm=strict)],
            runs,
        )
        for row in (*a, *b):
            if row["peak_rss_kib"] <= 0:
                raise ValueError("per-child peak RSS not supported by this host")
        ratios = {key: median(row[key] for row in b) / median(row[key] for row in a)
                  for key in ("eval_ns", "peak_rss_kib")}
        result.append({
            "name": name, "source_sha256": sha256(path), "ratios": ratios,
            "reference": a, "candidate": b,
            "threshold_met": all(ratio <= MAX_RATIO for ratio in ratios.values()) if strict else None,
        })
    if {row["name"] for row in result} != set(PACKED):
        raise ValueError("packed acceptance workloads not found")
    return result



def resource_profile(binary, settings):
    args = ("profile", CORPUS / "structure.flx")
    result = process(binary, args, settings)
    if result.returncode or result.stdout != STRUCTURE_OUTPUT:
        raise ValueError(f"profile changed ordinary execution: {fingerprint(result)!r}")
    lines = result.stderr.splitlines()
    if not lines or lines[0] != b"Resource profile":
        raise ValueError(f"missing resource profile: {result.stderr!r}")
    if not all(re.fullmatch(rb"\w+\t[0-9]+", line) for line in lines[1:]):
        raise ValueError(f"unknown resource profile: {result.stderr!r}")
    metrics = dict((k.decode("ascii"), int(v)) for k, v in
                   (line.split(b"\t") for line in lines[1:]))
    # Physical reservations and frame retention may improve. These charge and
    # wire observations are part of the language contract, not physical RSS.
    return {key: metrics[key] for key in ("work_units", "input_bytes", "output_bytes")}


def check_phases(binary, settings):
    result = process(binary, ("phases", CORPUS / "structure.flx"), settings)
    if result.returncode or result.stdout != STRUCTURE_OUTPUT:
        raise ValueError(f"phases changed ordinary execution: {fingerprint(result)!r}")
    lines = result.stderr.splitlines()
    labels = {line.partition(b"\t")[0] for line in lines}
    if (not all(re.fullmatch(rb"\w+\t[0-9]+", line) for line in lines)
            or len(labels) != len(lines)
            or not {name.encode("ascii") for name in PHASES}.issubset(labels)):
        raise ValueError(f"invalid phase data: {result.stderr!r}")


def verify_receipt(args, binaries, *, require_review=True):
    receipt = json.loads(args.receipt.read_text(encoding="utf-8"),
                         object_pairs_hook=unique_pairs, parse_constant=reject_constant)
    if (not isinstance(receipt, dict) or type(receipt.get("schema")) is not int
            or receipt.get("schema") != 1 or receipt.get("reference_revision") != ORACLE):
        raise ValueError(f"reference release receipt does not name pinned revision {ORACLE}")
    rev = receipt.get("candidate_revision", "")
    if rev == ORACLE or not re.fullmatch("[0-9a-f]{40}", rev):
        raise ValueError("candidate receipt must name a distinct full commit")
    if receipt.get("profile") != "release" or not receipt.get("rust_toolchain"):
        raise ValueError("matched release build and toolchain receipt required")
    if receipt.get("binaries") != binaries:
        raise ValueError("candidate/reference binaries do not match the build receipt")
    if binaries["reference"] == binaries["candidate"]:
        raise ValueError("candidate must not be the pinned reference executable")
    if not require_review:
        # Collect strict observations before review; do not force a reviewer
        # to assert closure merely to reproduce an open execution gap.
        return receipt
    if receipt.get("production_census") != dict.fromkeys(CENSUS, "complete"):
        raise ValueError("the independent production lowering/reachability census is incomplete")
    if receipt.get("unsupported") != []:
        raise ValueError("unsupported admitted operations or types remain")
    from consummatio import require_cutover_evidence
    evidence = getattr(args, "consummatio_receipt", None)
    if evidence is None:
        raise ValueError("cutover needs independently accepted Consummatio evidence")
    receipt["consummatio"] = require_cutover_evidence(evidence, rev, binaries)
    return receipt


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--reference-probe", type=Path)
    parser.add_argument("--candidate-probe", type=Path)
    parser.add_argument("--cutover", action="store_true",
                        help="Require the unflagged default VM. Add --skip-perf to replay correctness checks only.")
    parser.add_argument("--qualify-candidate", action="store_true",
                        help="Collect strict explicit-VM historical/ingress evidence before T.13; never authorizes cutover")
    parser.add_argument("--receipt", type=Path, help="Matched release build and review receipt (JSON)")
    parser.add_argument("--consummatio-receipt", type=Path,
                        help="Independently accepted twelve-gate Transitus D review and evidence archive")
    parser.add_argument("--registrum-preview", action="store_true",
                        help="Opt in on the CLI only for today's scalar preview; not a cutover check")
    parser.add_argument("--audit-preview", action="store_true",
                        help="Validate actual backend sidecars without certifying a cutover")
    parser.add_argument("--skip-perf", action="store_true",
                        help="Skip performance measurements and leave release cutover ineligible")
    parser.add_argument("--runs", type=int, default=9)
    args = parser.parse_args(argv)
    if args.runs < 1:
        parser.error("--runs must be positive")
    if bool(args.reference_probe) != bool(args.candidate_probe):
        parser.error("supply both embedding probes or neither")
    if args.qualify_candidate and (args.cutover or args.registrum_preview or args.audit_preview
                                   or not args.receipt or not args.reference_probe):
        parser.error("candidate qualification needs a receipt, both probes and no other mode")
    release_cutover = args.cutover and not args.skip_perf
    if args.cutover and (not args.receipt or not args.reference_probe or args.registrum_preview
                         or args.audit_preview or (release_cutover and not args.consummatio_receipt)):
        parser.error("cutover needs a receipt, both probes and the default VM. "
                     "Timed cutover also needs Consummatio evidence.")
    strict = args.cutover or args.qualify_candidate
    if strict and not args.skip_perf and args.runs < 9:
        parser.error("strict performance qualification needs >=9 measured pairs")
    if not args.skip_perf and platform.system() != "Linux":
        parser.error("RSS gate requires Linux wait4; use --skip-perf for correctness observations elsewhere")
    binaries = {
        key: digest
        for key, value in {
            "reference": args.reference, "candidate": args.candidate,
            "reference_probe": args.reference_probe, "candidate_probe": args.candidate_probe,
        }.items() if value is not None
        for digest in (sha256(value.resolve()),)
    }
    reference, candidate = args.reference.resolve(), args.candidate.resolve()
    candidate_execution = [candidate, "--backend", "vm"] if args.qualify_candidate else candidate
    candidate_probe_execution = args.candidate_probe.resolve() if args.candidate_probe else None
    if args.qualify_candidate:
        candidate_probe_execution = [candidate_probe_execution, "--candidate-vm"]
    switches = {"FLUX_REGISTRUM": "1"} if args.registrum_preview else {}
    receipt = verify_receipt(args, binaries, require_review=release_cutover) if strict else None
    if args.cutover:
        mode = "cutover" if release_cutover else "cutover-correctness"
    else:
        mode = "candidate-qualification" if args.qualify_candidate else "calibration"
    report = {
        "mode": mode,
        "cutover_eligible": False,
        "candidate_backend": "explicit-vm" if args.qualify_candidate else "default",
        "performance_requested": not args.skip_perf,
        "candidate_invocations": {
            "cli_prefix": list(map(os.fspath, invocation(candidate_execution, ()))),
            "embedding_prefix": (list(map(os.fspath, invocation(candidate_probe_execution, ())))
                                 if candidate_probe_execution is not None else None),
        },
        "platform": platform.platform(),
        "build": receipt,
        "starting_load": os.getloadavg() if hasattr(os, "getloadavg") else None,
        "binaries": binaries,
        "binary_versions": {
            label: run_cli(binary, "--version", timeout=30, text=True,
                           env=process_env(), check=True).stdout.strip()
            for label, binary in (("reference", reference), ("candidate", candidate))
        },
        "runner_sha256": sha256(Path(__file__)),
        "build_receipt_sha256": sha256(args.receipt) if strict else None,
        "consummatio_receipt_sha256": sha256(args.consummatio_receipt) if release_cutover else None,
        "corpus": {path.name: sha256(path) for path in sorted(CORPUS.iterdir()) if path.is_file()},
        "comparisons": [],
        "blockers": [],
    }
    imported = BENCH.parent / "examples/modules/effects/finalization.flx"
    report["corpus"]["examples/modules/effects/finalization.flx"] = sha256(imported)
    cases = list(corpus_cases())
    for case in cases:
        for path in (Path(arg) for arg in case.args):
            if path.is_file():
                report["corpus"][str(path.relative_to(ROOT))] = sha256(path)
                expected = path.parent / "expected.stdout"
                if expected.is_file():
                    report["corpus"][str(expected.relative_to(ROOT))] = sha256(expected)
    with TemporaryDirectory(prefix="transitus-") as directory:
        work = Path(directory)
        native_paths = {
            **PACKED,
            "deferred-order": ("query_vm_native_dispatch",),
            "stream-demand": ("stream_vm_native_dispatch",),
        }
        for workload in workloads():
            if workload.name in native_paths:
                path = work / f"{workload.name}.flx"
                path.write_text(workload.source, encoding="utf-8")
                report["corpus"][f"generated/{path.name}"] = sha256(path)
                cases.append(Case(workload.name, (str(path),), workload.stdout.encode("utf-8"),
                                  paths=native_paths[workload.name]))
        for optimize in (0, 1):
            settings = {"FLUX_OPTIMIZE": str(optimize)}
            reference_env = process_env(settings)
            candidate_env = process_env({**settings, **switches})
            try:
                expected_profile = resource_profile(reference, reference_env)
                if resource_profile(candidate_execution, candidate_env) != expected_profile:
                    raise ValueError("candidate changed logical-work or wire-byte observations")
                profile_audit = None
                if strict or args.audit_preview:
                    proof = work / f"profile-{optimize}.jsonl"
                    audited = resource_profile(candidate_execution, audit_settings(
                        candidate_env, proof, strict=strict,
                    ))
                    if audited != expected_profile:
                        raise ValueError("audit changed the logical profile")
                    profile_audit = read_audit(
                        proof, "profile", ("native_kernel",), strict=strict,
                    )
                report["comparisons"].append({
                    "case": "profile", "optimize": optimize, "audit": profile_audit,
                    "logical_metrics": expected_profile,
                })
            except (ValueError, KeyError, subprocess.SubprocessError) as error:
                report["blockers"].append(f"profile (optimize={optimize}): {error}")
            if strict:
                try:
                    check_phases(reference, reference_env)
                    check_phases(candidate_execution, candidate_env)
                    proof = work / f"phases-{optimize}.jsonl"
                    check_phases(candidate_execution, audit_settings(candidate_env, proof, strict=True))
                    report["comparisons"].append({
                        "case": "phases", "optimize": optimize,
                        "audit": read_audit(proof, "phases", ("native_kernel",), strict=True),
                    })
                except (ValueError, subprocess.SubprocessError) as error:
                    report["blockers"].append(f"phases (optimize={optimize}): {error}")
            modes = [(case, reference, candidate_execution, switches) for case in cases]
            modes += [
                (replace(case, name=f"{case.name}-checked", args=("run-hir", *case.args)),
                 reference, candidate_execution, switches) for case in cases if case.route == "cli"
            ]
            if args.reference_probe:
                modes.append((
                    embedding_case(),
                    args.reference_probe.resolve(),
                    candidate_probe_execution, {},
                ))
            for case, old, new, env in modes:
                try:
                    proof = (work / f"{case.name}-{optimize}.jsonl"
                             if strict or args.audit_preview else None)
                    audit = compare(case, old, new, optimize, baseline={}, switches=env,
                                    proof=proof, strict=strict)
                    report["comparisons"].append({"case": case.name, "optimize": optimize, "audit": audit})
                except (ValueError, subprocess.SubprocessError) as error:
                    report["blockers"].append(f"{case.name} (optimize={optimize}): {error}")
        if not args.skip_perf:
            try:
                report["performance"] = perf_report(reference, candidate_execution, work, args.runs,
                                                     switches, {}, strict=strict)
                for row in report["performance"]:
                    if row["threshold_met"] is False:
                        report["blockers"].append(
                            f"{row['name']} exceeded the packed gate: {row['ratios']!r}"
                        )
            except (ValueError, subprocess.SubprocessError) as error:
                report["blockers"].append(f"performance: {error}")
    report["ending_load"] = os.getloadavg() if hasattr(os, "getloadavg") else None
    for label, path in (("reference", args.reference), ("candidate", args.candidate),
                        ("reference_probe", args.reference_probe), ("candidate_probe", args.candidate_probe)):
        if path is not None and sha256(path.resolve()) != binaries[label]:
            report["blockers"].append(f"{label} binary changed during execution; observations invalid")
    for label, path, initial in (
            ("runner", Path(__file__), report["runner_sha256"]),
            ("build receipt", args.receipt, report["build_receipt_sha256"]),
            ("Consummatio receipt", args.consummatio_receipt, report["consummatio_receipt_sha256"])):
        if initial is not None and sha256(path) != initial:
            report["blockers"].append(f"{label} changed during execution; observations invalid")
    report["cutover_eligible"] = release_cutover and not report["blockers"]
    report["verdict"] = "GO" if report["cutover_eligible"] else "NO-GO"
    if args.qualify_candidate:
        report["strict_candidate_evidence_passed"] = not args.skip_perf and not report["blockers"]
        report["qualification_only"] = (
            "Strict explicit candidate VM observations for independent D review; no production-default switch or GO."
        )
    elif args.cutover and args.skip_perf:
        report["default_correctness_passed"] = not report["blockers"]
        report["qualification_only"] = (
            "Strict correctness observations of the unflagged default VM. Release cutover requires full review and performance evidence."
        )
    elif not args.cutover:
        report["calibration_only"] = (
            "Outcome agreement and samples are not evidence that the VM ran every operation."
        )
    print(json.dumps(report, indent=2))
    return int(bool(report["blockers"]))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f"Transitus blocked: {error}")
