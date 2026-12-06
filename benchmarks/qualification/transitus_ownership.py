#!/usr/bin/env python3
"""Non-certifying, per-execution Transitus ownership checks."""
import argparse
from dataclasses import dataclass, replace
from hashlib import sha256 as hash_bytes
import json
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from harness.common import process_env, run_cli, sha256
from transitus import (COUNTS, PHASES, Witness, read_audit, reject_constant,
                       unique_pairs, validate_reference_trace)
from transitus_perf import ownership_record
from transitus_routes import RESOURCES, metric_rows

BENCH = Path(__file__).resolve().parents[1]
MAX_AUDIT_BYTES = 16 * 1024
AUDIT_FIELDS = {"schema", "route", "backend", "paths", *COUNTS}
# Exact #257 schema-2 paths, not aliases to strict cutover case requirements.
AUDIT_PATHS = frozenset("""
closure_capture dense_vm_native_dispatch direct_call
host_leaf_entered host_leaf_returned indirect_call
nested_action_constructed nested_action_entered nested_action_returned
packed_matrix_completed partial_call query_vm_native_dispatch
root_action_constructed root_action_forced root_local_binds scalar
selected_match_arm_body selected_recovery_arm_body stream_vm_native_dispatch
strict_fold_stage_resumes strict_fold_vm_returns tail_transfer
""".split())
VM_EXCLUSIVE = AUDIT_PATHS - {"packed_matrix_completed", "strict_fold_stage_resumes"}


@dataclass(frozen=True)
class Case:
    name: str
    route: str | None
    argv: tuple[str, ...]
    status: int
    stdout: bytes
    opt_owner: str | None = None
    paths: tuple[tuple[str, int], ...] = ()
    fixture: str | None = None
    source: bytes | None = None
    stdin: bytes = b""


ROOT = (("root_action_constructed", 1), ("root_action_forced", 1))
CLOSED = "transitus/closed-root.flx"
FOLD = "qualification/transitus/fold.flx"
REPL_DECL = b"poly(x:z):z := + (* x x) 6z\n:type poly 6z\n"
CASES = (
    Case("ordinary-file", "cli", (), 42, b"", "vm", ROOT, CLOSED),
    Case("checked-alias", "cli", ("run-hir",), 42, b"", "vm", ROOT, CLOSED),
    Case("resource-profile", "profile", ("profile",), 42, b"", "vm", ROOT, CLOSED),
    Case("phase-ingress", "phases", ("phases",), 0, b"", "vm", ROOT, CLOSED),
    Case(
        "reusable-force", "cli", (), 42, b"", "vm",
        ROOT + (("nested_action_constructed", 1), ("nested_action_entered", 2),
                ("nested_action_returned", 2)),
        "qualification/transitus/ordinary-suspension.flx",
    ),
    Case(
        "reditus-call-force", "cli", (), 25, b"", "vm",
        ROOT + (("nested_action_entered", 2), ("nested_action_returned", 2),
                ("direct_call", 3), ("indirect_call", 3)),
        "qualification/transitus/reditus.flx",
    ),
    Case(
        "mixed-strict-fold", "cli", (), 0, b"(123456, 77)\n", "mixed",
        (("strict_fold_stage_resumes", 12), ("strict_fold_vm_returns", 6)), FOLD,
    ),
    Case(
        "declined-sequence", "cli", (), 0, b"[1 2]\n", "hir",
        source=b"xs := [1z 2z]\n!^ =>\n    ! print xs\n",
    ),
    Case("repl-evaluation", "repl", ("repl",), 0, b"z\n42 : z\n", "vm",
         ROOT + (("direct_call", 1),), stdin=REPL_DECL + b"poly 6z\n:quit\n"),
    Case("actio-nested", "cli", (), 17, b"", "vm",
         ROOT + (("nested_action_entered", 2), ("nested_action_returned", 2),
                 ("direct_call", 3)), "qualification/transitus/actio-ii/mixed.flx"),
    Case("actio-guarded", "cli", (), 19, b"", "vm",
         ROOT + (("nested_action_entered", 1), ("nested_action_returned", 1),
                 ("host_leaf_entered", 1), ("host_leaf_returned", 1)),
         "qualification/transitus/actio-ii/guarded-pid.flx"),
    Case("actio-typed", "cli", (), 21, b"", "vm",
         ROOT + (("nested_action_entered", 4), ("nested_action_returned", 4)),
         "qualification/transitus/actio-ii/typed-return.flx"),
    Case("check-does-not-force", None, ("check",), 0, b"", fixture=FOLD),
    Case("type-does-not-evaluate", None, ("repl",), 0, b"z\n",
         stdin=REPL_DECL + b":quit\n"),
)


def read_witness(audit, route):
    if route is None:
        if audit.exists() or audit.is_symlink():
            raise ValueError("non-executing command produced an audit record")
        return None
    if audit.is_symlink() or not audit.is_file():
        raise ValueError("missing or non-regular execution witness")
    with audit.open("rb") as source:
        raw = source.read(MAX_AUDIT_BYTES + 1)
    if not 0 < len(raw) <= MAX_AUDIT_BYTES:
        raise ValueError("empty or oversized execution witness")
    if not raw.endswith(b"\n") or raw.count(b"\n") != 1:
        raise ValueError("expected exactly one complete, independent audit record")
    row = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_pairs,
                     parse_constant=reject_constant)
    if (type(row) is not dict or set(row) != AUDIT_FIELDS
            or type(row["schema"]) is not int or row["schema"] != 2
            or row["route"] != route):
        raise ValueError("wrong witness schema or ingress route")
    if any(type(row[k]) is not int or row[k] < 0 for k in COUNTS):
        raise ValueError("invalid execution counts")
    paths = row["paths"]
    if type(paths) is not dict or set(paths) != AUDIT_PATHS:
        raise ValueError("incomplete or unknown schema-2 path inventory")
    if (any(type(n) is not int or n < 0 for n in paths.values())
            or paths["scalar"] != row["vm_instructions"]):
        raise ValueError("invalid path counts or inconsistent scalar dispatch")
    if (row["hir_fallback_entries"] > row["hir_eval_entries"]
            or (row["vm_instructions"] and not row["image_entries"])
            or (row["image_entries"] and row["unsupported_entries"])):
        raise ValueError("contradictory dispatch and admission counts")
    hir = row["hir_eval_entries"] or row["hir_root_action_entries"]
    vm = row["vm_instructions"]
    owner = ("mixed" if vm else "hir") if hir else ("vm" if vm else "none")
    if row["backend"] != owner:
        raise ValueError("witness backend contradicts actual dispatch counts")
    if not vm and any(paths[k] for k in VM_EXCLUSIVE):
        raise ValueError("VM-exclusive path count without virtual instructions")
    # Stage progress is not a VM return. It can occur in a HIR prefix, but
    # the fold cursor cannot have started after the whole image declined.
    if row["unsupported_entries"] and paths["strict_fold_stage_resumes"]:
        raise ValueError("staged progress after full image decline")
    return row


def expect_owner(case, opt_in, row):
    if case.route is None:
        if row is not None:
            raise ValueError("non-executing observation must have no runtime witness")
        return
    owner = case.opt_owner if opt_in else "hir"
    if row is None or row["backend"] != owner:
        actual = None if row is None else row["backend"]
        raise ValueError(f"expected {owner} owner, observed {actual}")
    expected_declined = int(opt_in and owner == "hir")
    if row["unsupported_entries"] != expected_declined:
        raise ValueError("unexpected full image decline count")
    if row["hir_root_action_entries"] != int(owner != "vm"):
        raise ValueError("unexpected legacy root driver entry")
    expected_hir = owner != "vm"
    if (row["hir_eval_entries"] > 0) != expected_hir:
        raise ValueError("expected ownership is missing its actual HIR dispatch")
    expected_fallback = row["hir_eval_entries"] if opt_in and expected_hir else 0
    if row["hir_fallback_entries"] != expected_fallback:
        raise ValueError("unexpected HIR fallback coverage")
    if owner == "hir" and row["image_entries"]:
        raise ValueError("unexpected VM image entry on HIR route")
    if not opt_in and row["paths"]["strict_fold_stage_resumes"]:
        raise ValueError("staged fold progress on the default route")
    for name, count in case.paths:
        if row["paths"].get(name) != (count if opt_in else 0):
            raise ValueError(f"missing or unexpected {name} on this execution")


def outcome(case, result):
    if (result.returncode, result.stdout) != (case.status, case.stdout):
        raise ValueError(f"unexpected status/output: {result.returncode}, {result.stdout!r}")
    if case.route == "profile":
        header, _, body = result.stderr.partition(b"\n")
        if header != b"Resource profile":
            raise ValueError("missing resource profile")
        values = metric_rows(body, RESOURCES)
        # Physical memory and layout may differ; only logical charges and I/O
        # participate in the behavioral comparison.
        return {k: values[k] for k in RESOURCES}
    if case.route == "phases":
        values = metric_rows(result.stderr, PHASES)
        if set(values) != set(PHASES):
            raise ValueError("unexpected phase labels")
        # Validate labels only. Never compare or publish a timing sample.
        return {}
    if result.stderr:
        raise ValueError(f"unexpected diagnostics: {result.stderr!r}")
    return {}


def candidate_case(case):
    if case.name == "mixed-strict-fold":
        return replace(case, name="owned-strict-fold", paths=ROOT + (
            ("seeded_fold_published", 2), ("strict_fold_stage_resumes", 0),
            ("strict_fold_vm_returns", 12),
        ))
    if case.name == "declined-sequence":
        return replace(case, name="owned-sequence", paths=ROOT + (
            ("host_leaf_entered", 1), ("host_leaf_returned", 1),
        ))
    if case.name == "repl-evaluation":
        return replace(case, stdin=REPL_DECL + b"poly 6z\npoly 6z\n:quit\n",
                       stdout=b"z\n42 : z\n42 : z\n")
    return case


def read_candidate_witness(audit, case, backend):
    if case.route is None:
        return read_witness(audit, None)
    strict = backend == "vm"
    contract = Witness(case.name, exact=case.paths)
    witnesses = (contract, contract) if case.route == "repl" else (contract,)
    proof = read_audit(audit, case.route, (), strict=strict,
                       witnesses=witnesses if strict else (), include_records=True)
    for row in proof["records"]:
        ownership_record(row, case.route, backend, contract)
        trace = validate_reference_trace(row)
        if strict and trace:
            raise ValueError("strict VM emitted reference trace entries")
    return proof


def run_case(binary, case, scratch, *, strict_candidate=False):
    data = (BENCH / case.fixture).read_bytes() if case.fixture else case.source
    argv = list(case.argv)
    name = None
    if data is not None:
        name = Path(case.fixture).name if case.fixture else f"{case.name}.flx"
        argv.append(name)
    audited_runs = []
    for optimize in (0, 1):
        default_outcome = None
        for opt_in in (False, True):
            backend = "vm" if opt_in else "hir"
            selection = f"backend={backend}" if strict_candidate else f"registrum={opt_in}"
            state = f"{case.name}/optimize={optimize}/{selection}"
            label = f"{optimize}-{int(opt_in)}"
            plain_dir = scratch / f"{label}-plain"
            audit_dir = scratch / f"{label}-audited"
            audit = audit_dir / "audit.jsonl"
            try:
                env = process_env({"NO_COLOR": "1", "TERM": "dumb", "FLUX_OPTIMIZE": str(optimize)})
                if opt_in and not strict_candidate:
                    env["FLUX_REGISTRUM"] = "1"
                prefix = ["--backend", backend] if strict_candidate else []
                command = [str(binary), *prefix, *argv]

                def invoke(directory, settings):
                    directory.mkdir()
                    fixture = directory / name if name is not None else None
                    if fixture is not None:
                        fixture.write_bytes(data)
                        if fixture.read_bytes() != data:
                            raise ValueError("fixture changed before invocation")
                    result = run_cli(command[0], *command[1:], input=case.stdin,
                                            cwd=directory, env=settings, timeout=30)
                    if (fixture is not None and
                            (fixture.is_symlink() or fixture.read_bytes() != data)):
                        raise ValueError("fixture changed during invocation")
                    return result

                plain = outcome(case, invoke(plain_dir, env))
                audit_env = {**env, "FLUX_BACKEND_AUDIT": str(audit)}
                if strict_candidate:
                    audit_env["FLUX_BACKEND_AUDIT_REFERENCE"] = "strict" if opt_in else "observe"
                    audit_env["FLUX_BACKEND_AUDIT_TRACE_LIMIT"] = "256"
                observed = outcome(case, invoke(audit_dir, audit_env))
                if observed != plain:
                    raise ValueError("audit changed logical work/I/O")
                if not opt_in:
                    default_outcome = observed
                elif observed != default_outcome:
                    raise ValueError("execution modes disagree on logical work/I/O")
                if strict_candidate:
                    witness = read_candidate_witness(audit, case, backend)
                else:
                    witness = read_witness(audit, case.route)
                    expect_owner(case, opt_in, witness)
            except (ValueError, OSError, subprocess.SubprocessError) as error:
                raise ValueError(f"{state}: {error}") from error
            audited_runs.append({
                "optimize": optimize,
                **({"backend": backend, "argv": command[1:]} if strict_candidate else
                   {"registrum": "opt-in" if opt_in else "unset"}),
                "status": case.status,
                "stdout_sha256": hash_bytes(case.stdout).hexdigest(),
                "logical_resources": observed,
                "witness": witness,
            })
    return {
        "case": case.name, "argv": argv,
        "fixture_sha256": hash_bytes(data).hexdigest() if data is not None else None,
        "stdin_sha256": hash_bytes(case.stdin).hexdigest(),
        "runs": audited_runs,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--binary-sha256", required=True, help="exact audited artifact identity")
    parser.add_argument("--strict-candidate", action="store_true",
                        help="sample current explicit HIR and strict VM executions")
    options = parser.parse_args()
    try:
        binary = options.binary.resolve(strict=True)
        if not re.fullmatch("[0-9a-f]{64}", options.binary_sha256):
            raise ValueError("expected a lowercase SHA-256")
        if not binary.is_file() or sha256(binary) != options.binary_sha256:
            raise ValueError("binary does not match the expected SHA-256")
        with TemporaryDirectory(prefix="flux-ownership-gate-") as base:
            cases = []
            for case in CASES:
                if options.strict_candidate:
                    case = candidate_case(case)
                scratch = Path(base) / case.name
                scratch.mkdir()
                cases.append(run_case(binary, case, scratch, strict_candidate=options.strict_candidate))
        if sha256(binary) != options.binary_sha256:
            raise ValueError("binary changed during verification")
    except (ValueError, OSError) as error:
        parser.exit(1, f"Transitus ownership blocked: {error}\n")
    print(json.dumps({
        "schema": 1,
        "kind": "sampled-per-case-ownership",
        **({"selection": "explicit-hir-and-strict-vm"} if options.strict_candidate else {}),
        "runner_sha256": sha256(Path(__file__).resolve()),
        "binary_sha256": options.binary_sha256,
        "cutover_eligible": False,
        "timings_reported": False,
        "unmeasured_routes": ["embedding"],
        "cases": cases,
    }, indent=2))


if __name__ == "__main__":
    main()
