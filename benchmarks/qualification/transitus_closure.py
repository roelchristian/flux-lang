#!/usr/bin/env python3
"""Check externally captured named Transitus witnesses; never certify execution closure."""

import argparse
from collections import Counter
from dataclasses import dataclass
from hashlib import sha256 as hash_bytes
import json
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from harness.common import sha256
from harness.protocol import read_build_receipt, read_profile
from transitus import (COUNTS, REFERENCE_BOUNDARY, REFERENCE_ENV, REFERENCE_MODE, REFERENCE_REFUSALS,
                       Witness, reject_constant, unique_pairs, validate_audit_row,
                       validate_reference_trace)

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))
from transitus_census import MANIFEST, check as check_inventory

SCHEMA = "flux-transitus-closure-evidence-v1"
REPORT = "flux-transitus-closure-report-v1"
TRACE = "FLUX_BACKEND_AUDIT_TRACE_LIMIT"
POLICIES = (0, 1)
BACKENDS = ("hir", "vm")
MAX_CAPTURE_BYTES = 4 * 1024 * 1024
STAGED_CONTRACTS = ("b12-generic", "b13-retained-negate")
LEGACY_BRIDGE = "tests/fixtures/streams/opaque.flx"


@dataclass(frozen=True)
class Spec:
    fixture: str
    stdout: str
    work: int
    initializers: int
    paths: dict[str, int]


SPECS = {
    "query-stream-fold-packed": Spec(
        "benchmarks/nucleus_ii/ready-in-query.flx", "before\n[{id := 1}]\nafter\n", 163, 3,
        {
            "query_owned": 1, "query_callback_entered": 1, "query_callback_returned": 1,
            "query_published": 1, "stream_owned": 1, "stream_callback_entered": 2,
            "stream_callback_returned": 2, "stream_published": 1, "seeded_fold_published": 1,
            "host_leaf_returned": 3,
        },
    ),
    "contextual-traversal": Spec(
        "tests/fixtures/traversal/owned-contextual.flx",
        "?1 []\n?1 [2 4]\n?0\nok []\nok [2 4]\nerr 44\n", 178, 0,
        {
            "sequence_traversal_owned": 6, "traversal_callback_entered": 8,
            "traversal_callback_returned": 8, "traversal_published": 6, "host_leaf_returned": 6,
        },
    ),
    "staged-once-generic": Spec(
        "benchmarks/nucleus_ii/staged-once.flx",
        "staged input\narray [3 2] [0 -0 -1 -3 2 4]\n", 59, 1,
        {
            "nested_action_entered": 1, "nested_action_returned": 1,
            "host_leaf_returned": 2, "dense_vm_native_dispatch": 5,
        },
    ),
}
STARTUP_FIELDS = ("initializers_entered", "initializers_returned", "initializers_published")
SCOPE_GAPS = {
    "core-gap", "fold", "guarded-host-leaf", "query-owned", "ref", "select", "shape-return",
    "startup-claim", "stream-owned", "traversal-owned",
}


def require_columns(obj, keys, label):
    if type(obj) is not dict or set(obj) != set(keys):
        raise ValueError(f"{label}: missing or unknown fields")


def exact_counts(row, expected, label):
    if type(row) is not dict:
        raise ValueError(f"missing {label} counts")
    for key, value in expected.items():
        if type(row.get(key)) is not int or row[key] != value:
            raise ValueError(f"{label}: expected {key}={value}, got {row.get(key)!r}")


def environment(policy, backend):
    return {"FLUX_OPTIMIZE": str(policy), REFERENCE_ENV: "strict" if backend == "vm" else "observe",
            TRACE: "256"}


def expected_cli(spec, backend):
    return ["--backend", backend, "profile", spec.fixture]


def contract(name, opt, staged_contract="b12-generic"):
    paths = {
        "root_action_constructed": 1, "root_action_forced": 1,
        "ready_packed_committed": opt if name == "query-stream-fold-packed" else 0,
        "ready_packed_replayed": 0, **SPECS[name].paths,
    }
    if name == "staged-once-generic" and staged_contract == "b13-retained-negate":
        paths.update(staged_packed_committed=opt, dense_vm_native_dispatch=5 - 2 * opt)
    return paths


def validate_observation(row, name, policy, backend, file_hash, staged_contract):
    require_columns(row, (
        "case", "optimize", "backend", "fixture_sha256", "argv", "flux_settings",
        "status", "stdout", "stderr_profile", "audit",
    ), "observation")
    spec = SPECS[name]
    if row["fixture_sha256"] != file_hash:
        raise ValueError("fixture digest differs from the reviewed repository file")
    if row["argv"] != expected_cli(spec, backend) or row["flux_settings"] != environment(policy, backend):
        raise ValueError("missing explicit selected backend/optimizer or unexpected Flux override")
    if type(row["status"]) is not int or row["status"] != 0:
        diagnostic = row["stderr_profile"]
        excerpt = f": {diagnostic[:250]}" if isinstance(diagnostic, str) and diagnostic else ""
        raise ValueError(f"valid source refused or failed (exit {row['status']!r}){excerpt}")
    if row["stdout"] != spec.stdout:
        raise ValueError("non-golden output (including effects, order or signed zero)")
    if type(row["stderr_profile"]) is not str:
        raise ValueError("missing raw profile stderr")
    resources = read_profile(row["stderr_profile"].encode("ascii"))
    exact_counts(resources, {
        "work_units": spec.work, "input_bytes": 0, "output_bytes": len(spec.stdout.encode("utf-8")),
    }, "logical resource profile")
    audit = row["audit"]
    strict = backend == "vm"
    expected = contract(name, policy, staged_contract)
    validate_audit_row(audit, "profile", Witness(name, exact=tuple(expected.items())), strict)
    trace = validate_reference_trace(audit)
    if audit["reference_trace"]["limit"] != 256:
        raise ValueError("trace bound differs from the declared capture")
    if strict:
        exact_counts(audit.get("startup"), dict.fromkeys(STARTUP_FIELDS, spec.initializers), "startup")
        if trace:
            raise ValueError("strict VM has material reference entries")
    else:
        exact_counts(audit, {
            "vm_instructions": 0, "image_entries": 0, "hir_fallback_entries": 0,
            "unsupported_entries": 0, REFERENCE_REFUSALS: 0,
        }, "explicit HIR")
        if (audit["backend"] != "hir" or audit.get(REFERENCE_MODE) != "observe"
                or audit["hir_eval_entries"] <= 0
                or not any(event["hir_dispatches"] and event["first_reference_reason"] == "reference_selected"
                           for event in trace)
                or any(event["owner"] != "hir" or event["delegate"] is not None for event in trace)):
            raise ValueError("explicit HIR evidence is missing or includes delegation")
    return {key: resources[key] for key in ("work_units", "input_bytes", "output_bytes")}


def legacy_bridge_receipt(row, root):
    """Optional negative control already exercised by Probatio V; not an injected bridge."""
    require_columns(row, (
        "fixture_sha256", "argv", "flux_settings", "status", "stdout", "stderr", "audit",
    ), "negative observation")
    expected_settings = {"FLUX_REGISTRUM": "1", "FLUX_OPTIMIZE": "1", REFERENCE_ENV: "strict",
                         TRACE: "256"}
    if (row["fixture_sha256"] != sha256(root / LEGACY_BRIDGE)
            or row["argv"] != [LEGACY_BRIDGE] or row["flux_settings"] != expected_settings):
        raise ValueError("negative control does not identify the reviewed legacy bridge fixture")
    if (type(row["status"]) is not int or row["status"] != 1 or row["stdout"] != "before\n"
            or type(row["stderr"]) is not str
            or "strict backend audit refused reference evaluator re-entry" not in row["stderr"]):
        raise ValueError("negative bridge did not preserve the authored output prefix and refusal")
    audit = row["audit"]
    validate_audit_row(audit, "cli", Witness("legacy-bridge-refusal"), strict=False)
    trace = validate_reference_trace(audit)
    exact_counts(audit, {REFERENCE_REFUSALS: 1, "unsupported_entries": 0}, "negative control")
    if audit["backend"] != "mixed" or audit.get(REFERENCE_MODE) != "strict":
        raise ValueError("negative control did not exercise the known Preview callback bridge")
    if audit["reference_trace"]["limit"] != 256:
        raise ValueError("negative trace bound differs from declared capture")
    refused, = [event for event in trace if event["refused"]]
    if (refused["origin"], refused["phase"], refused["continuation"], refused["stage"],
            refused["machine"]["instruction"]) != (
            "stream.unary", "callback_execution", "stream_cursor", "root_force", "stream.collect"):
        raise ValueError("single refusal was not the reviewed native stream callback boundary")
    return {"status": "verified_existing_preview_control", "refusals": 1,
            "counts_as_positive_vm_evidence": False}


def fixture_matrix(root):
    return {name: {
        "fixture": spec.fixture, "fixture_sha256": sha256(root / spec.fixture),
        "stdout_sha256": hash_bytes(spec.stdout.encode("utf-8")).hexdigest(),
        "work_units": spec.work, "initializers": spec.initializers,
        "policies": list(POLICIES),
    } for name, spec in SPECS.items()}


def static_boundaries(root):
    inventory = check_inventory(root)
    noted = {}
    for row in inventory:
        if row["policy"] in SCOPE_GAPS:
            noted[row["policy"]] = {key: row[key] for key in ("owner", "domain", "evidence")}
    return {
        "source": "validator checkout, not a claim about a separately built candidate",
        "manifest_sha256": sha256(root / MANIFEST),
        "checker_sha256": sha256(root / "tools" / "transitus_census.py"),
        "classification_counts": dict(sorted(Counter(row["owner"] for row in inventory).items())),
        "reviewed_scope_boundaries": noted,
        "not_proof_of_runtime_reachability": True,
    }


def complete_matrix(capture, root, fixtures):
    staged_contract = capture.get("staged_contract", STAGED_CONTRACTS[0])
    if staged_contract not in STAGED_CONTRACTS:
        raise ValueError("unknown staged witness contract")
    expected = {(name, policy, backend) for name in SPECS for policy in POLICIES
                for backend in BACKENDS}
    rows = {}
    duplicates = set()
    unresolved = []
    if type(capture.get("observations")) is not list:
        raise ValueError("missing observations array")
    for row in capture["observations"]:
        if type(row) is not dict:
            unresolved.append("unknown non-object observation")
            continue
        name, policy, backend = (row.get(key) for key in ("case", "optimize", "backend"))
        if (type(name) is not str or type(policy) is not int or type(backend) is not str
                or (name, policy, backend) not in expected):
            unresolved.append("unknown case, backend or optimization policy")
            continue
        key = name, policy, backend
        if key in rows:
            duplicates.add(key)
            unresolved.append(f"{name}/optimize={policy}/{backend}: duplicate receipt")
        else:
            rows[key] = row
    results = []
    for name in SPECS:
        for policy in POLICIES:
            pair = {}
            failures = {}
            for backend in BACKENDS:
                key = name, policy, backend
                if key in duplicates:
                    failures[backend] = "duplicate receipt"
                elif key not in rows:
                    failures[backend] = "missing observation"
                else:
                    try:
                        pair[backend] = validate_observation(
                            rows[key], name, policy, backend, fixtures[name]["fixture_sha256"], staged_contract,
                        )
                    except (ValueError, KeyError, TypeError) as error:
                        failures[backend] = str(error)
            if not failures and pair["hir"] != pair["vm"]:
                failures["parity"] = "logical resources differ"
            results.append({
                "case": name, "optimize": policy,
                "status": "unresolved" if failures else "verified_external_pair",
                "logical_resources": pair, "reasons": failures,
            })
    control = {"status": "not_supplied", "counts_as_positive_vm_evidence": False}
    if "legacy_bridge_negative" in capture:
        try:
            control = legacy_bridge_receipt(capture["legacy_bridge_negative"], root)
        except (ValueError, KeyError, TypeError) as error:
            control.update(status="unresolved", reason=str(error))
            unresolved.append("supplied negative bridge receipt is unresolved")
    resolved = not unresolved and all(row["status"] != "unresolved" for row in results)
    return results, unresolved, control, resolved


def source_receipt(capture, revision, binary_digest, build_digest):
    required = {"schema", "candidate_revision", "binary_sha256", "build_receipt_sha256",
                "observations"}
    optional = {"legacy_bridge_negative", "staged_contract"}
    if type(capture) is not dict or not required <= set(capture) <= required | optional:
        raise ValueError("capture schema has missing or unknown fields")
    if (capture["schema"] != SCHEMA or capture["candidate_revision"] != revision
            or capture["binary_sha256"] != binary_digest or capture["build_receipt_sha256"] != build_digest):
        raise ValueError("capture is not bound to the requested candidate build")


def load_capture(path):
    with path.open("rb") as file:
        raw = file.read(MAX_CAPTURE_BYTES + 1)
    if len(raw) > MAX_CAPTURE_BYTES:
        raise ValueError("external capture is oversized")
    return (json.loads(raw.decode("utf-8"), object_pairs_hook=unique_pairs, parse_constant=reject_constant),
            hash_bytes(raw).hexdigest())


def build_details(path, digest, revision):
    details = read_build_receipt(path, digest)
    features = details.get("cargo_features")
    if (details["revision"] != revision or details["profile"] != "release"
            or not details["locked"] or not details["clean"]
            or not re.search(r"(?m)^release: 1\.85\.0$", details["rustc_vv"])
            or type(features) is not list or not all(type(key) is str for key in features)
            or len(features) != len(set(features)) or "backend-audit" not in features):
        raise ValueError("release receipt needs the exact clean locked candidate and audit feature set")
    return details


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dry-run", action="store_true", help="list the unmeasured matrix; never run Flux")
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--build-receipt", type=Path)
    parser.add_argument("--candidate-revision")
    parser.add_argument("--evidence", type=Path, help="externally captured JSON envelope")
    parser.add_argument("--output", type=Path, help="write to a new file")
    args = parser.parse_args(argv)
    inputs = (args.binary, args.build_receipt, args.candidate_revision, args.evidence)
    if (args.dry_run and any(inputs)) or (not args.dry_run and not all(inputs)):
        parser.error("use --dry-run by itself or specify all artifact/evidence arguments")
    if args.candidate_revision and not re.fullmatch(r"[0-9a-f]{40}", args.candidate_revision):
        parser.error("candidate revision must be an exact lowercase commit SHA")
    if args.output and (args.output.exists() or args.output.is_symlink()):
        parser.error("refusing an existing report destination")
    try:
        fixtures = fixture_matrix(ROOT)
        report = {
            "schema": REPORT, "proof_scope": "three named CLI profile workloads",
            "validator_sha256": sha256(Path(__file__).resolve()),
            "execution_performed": False, "dry_run": args.dry_run,
            "production_execution_closure": "unresolved", "cutover_eligible": False,
            "fixtures": fixtures, "static_inventory": static_boundaries(ROOT),
        }
        if args.dry_run:
            capture = {"observations": []}
        else:
            if not args.binary.is_file():
                raise ValueError("missing candidate binary")
            binary_digest = sha256(args.binary)
            build_digest = sha256(args.build_receipt)
            build = build_details(args.build_receipt, binary_digest, args.candidate_revision)
            capture, evidence_digest = load_capture(args.evidence)
            source_receipt(capture, args.candidate_revision, binary_digest, build_digest)
            report.update(candidate_revision=args.candidate_revision, binary_sha256=binary_digest,
                          build_receipt_sha256=build_digest, evidence_sha256=evidence_digest, build=build)
        rows, unresolved, negative, checked = complete_matrix(capture, ROOT, fixtures)
        if not args.dry_run and (sha256(args.binary) != binary_digest
                                 or sha256(args.build_receipt) != build_digest
                                 or sha256(args.evidence) != evidence_digest):
            raise ValueError("candidate artifact or receipt changed during validation")
        report.update(named_status="verified_external_pairs" if checked else "unresolved",
                      named_pairs=rows, unresolved=unresolved, legacy_bridge_negative=negative,
                      staged_contract=capture.get("staged_contract", STAGED_CONTRACTS[0]))
        output = json.dumps(report, indent=2, allow_nan=False) + "\n"
        if args.output:
            with args.output.open("x", encoding="utf-8") as file:
                file.write(output)
        else:
            sys.stdout.write(output)
        return 0 if checked else 1
    except (ValueError, OSError, IndexError) as error:
        print(f"Transitus named closure evidence unresolved: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
