#!/usr/bin/env python3
"""Check independently accepted Transitus D evidence; never run or waive a gate."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
CONTRACT = ROOT / "docs/transitus-d-contract.json"
REGISTER = ROOT / "docs/transitus-d-blockers.json"
SCHEMA = "flux-consummatio-review-v1"
SHA = re.compile(r"[0-9a-f]{64}\Z")
REVISION = re.compile(r"[0-9a-f]{40}\Z")
MAX_DOCUMENT_BYTES = 128 * 1024 * 1024


def unique_pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key: {key}")
        result[key] = value
    return result


def reject_constant(value):
    raise ValueError(f"non-finite JSON number: {value}")


def document(path):
    path = Path(path)
    if not path.is_file() or path.stat().st_size > MAX_DOCUMENT_BYTES:
        raise ValueError(f"missing or oversized evidence: {path}")
    raw = path.read_bytes()
    value = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_pairs,
                       parse_constant=reject_constant)
    if not isinstance(value, dict):
        raise ValueError(f"expected JSON object: {path}")
    return value, sha256(raw).hexdigest()


def acceptance_contract():
    contract, digest = document(CONTRACT)
    register, register_digest = document(REGISTER)
    if (contract.get("schema") != "flux-consummatio-contract-v1"
            or register.get("schema") != "flux-consummatio-blockers-v1"
            or register.get("contract_version") != contract.get("version")):
        raise ValueError("incompatible Consummatio contract/blocker register")
    gates = {gate["id"]: gate for gate in contract["gates"]}
    blockers = {blocker["id"]: blocker for blocker in register["blockers"]}
    if len(gates) != 12 or len(gates) != len(contract["gates"]):
        raise ValueError("contract must enumerate twelve distinct mandatory gates")
    if not all(gate.get("mandatory") is True and gate.get("evidence_kinds")
               for gate in gates.values()):
        raise ValueError("all Consummatio gates are mandatory and require evidence")
    if not blockers or len(blockers) != len(register["blockers"]):
        raise ValueError("blocker register must be finite, nonempty and unique")
    for blocker in blockers.values():
        if not blocker.get("gates") or not set(blocker["gates"]) <= gates.keys():
            raise ValueError("blocker refers to an unknown acceptance gate")
    return contract, gates, blockers, digest, register_digest


def exact_rows(rows, expected, label):
    if not isinstance(rows, list) or not all(isinstance(row, dict) for row in rows):
        raise ValueError(f"{label} must enumerate every ID exactly once")
    result = {}
    for row in rows:
        name = row.get("id")
        if not isinstance(name, str) or name in result:
            raise ValueError(f"duplicate/invalid {label} ID")
        result[name] = row
    if result.keys() != expected.keys():
        raise ValueError(f"{label} omit or introduce contract IDs")
    return result


def require_identity(value, revision, binaries):
    if value.get("candidate_revision") != revision or value.get("binaries") != binaries:
        raise ValueError("evidence does not bind the same candidate revision and binaries")


def review_evidence(receipt_path, revision, binaries=None):
    """Validate assertions AND their archived bytes; assertions are not build provenance.

    The reviewer is a trusted external actor, as in the existing Transitus
    production census. Identity strings and digests cannot prove independence
    or that an arbitrary log was honestly collected. The existing executable
    cutover runner must still succeed after this evidence check.
    """
    contract, gates, blockers, contract_hash, register_hash = acceptance_contract()
    if not isinstance(revision, str) or not REVISION.fullmatch(revision):
        raise ValueError("an exact full candidate commit is required")
    report = {
        "schema": "flux-consummatio-verdict-v1", "candidate_revision": revision,
        "contract_version": contract["version"], "contract_sha256": contract_hash,
        "blocker_register_sha256": register_hash, "verdict": "NO-GO",
        "cutover_eligible": False, "evidence_accepted": False,
        "gates": [{"id": key, "status": "unqualified", "requirement": gate["requirement"]}
                  for key, gate in gates.items()],
        "blockers": [{"id": key, "status": "open", "closure_criterion": blocker["closure_criterion"]}
                     for key, blocker in blockers.items()],
        "limitations": ["External review assertions are not authenticated provenance.",
                        "Accepted D evidence cannot replace the executable historical Transitus cutover gate."],
    }
    if receipt_path is None:
        report["reason"] = "No independently accepted release evidence supplied."
        return report
    receipt_path = Path(receipt_path).resolve(strict=True)
    receipt, receipt_hash = document(receipt_path)
    report["receipt_sha256"] = receipt_hash
    if (receipt.get("schema") != SCHEMA or receipt.get("contract_sha256") != contract_hash
            or receipt.get("blocker_register_sha256") != register_hash):
        raise ValueError("review must bind this exact versioned contract and blocker register")
    if binaries is None:
        binaries = receipt.get("binaries")
    if (not isinstance(binaries, dict)
            or set(binaries) != {"reference", "candidate", "reference_probe", "candidate_probe"}
            or any(not isinstance(v, str) or not SHA.fullmatch(v) for v in binaries.values())):
        raise ValueError("review requires the four exact Transitus binary hashes")
    require_identity(receipt, revision, binaries)
    authors, reviewer = receipt.get("implementation_authors"), receipt.get("reviewer")
    if (not isinstance(authors, list) or not authors or not all(isinstance(a, str) and a.strip() for a in authors)
            or not isinstance(reviewer, str) or not reviewer.strip()
            or reviewer.strip().casefold() in {author.strip().casefold() for author in authors}):
        raise ValueError("reviewer must be identified and distinct from implementation authors")
    artifacts = receipt.get("artifacts")
    if not isinstance(artifacts, dict) or not artifacts:
        raise ValueError("review needs archived evidence artifacts")
    loaded = {}
    for name, item in artifacts.items():
        if not isinstance(item, dict) or not isinstance(name, str) or not name:
            raise ValueError("invalid evidence artifact")
        require_identity(item, revision, binaries)
        relative = item.get("path")
        if not isinstance(relative, str) or not relative or Path(relative).is_absolute():
            raise ValueError("artifact paths must be relative to the review receipt")
        path = (receipt_path.parent / relative).resolve(strict=True)
        if not path.is_file() or path.stat().st_size > MAX_DOCUMENT_BYTES:
            raise ValueError(f"missing/oversized evidence artifact: {name}")
        raw = path.read_bytes()
        digest = sha256(raw).hexdigest()
        if digest != item.get("sha256"):
            raise ValueError(f"evidence bytes changed: {name}")
        kind = item.get("kind")
        if kind == "performance-report":
            # This adapter recomputes gates from archived raw pairs, audits,
            # host controls and phase observations, rather than trusting pass.
            from transitus_perf import validate_qualification_report
            value, _ = document(path)
            validate_qualification_report(value, revision, binaries["candidate"])
        elif kind == "command-log":
            if not raw.strip():
                raise ValueError(f"empty reproduction/review log: {name}")
        else:
            value, _ = document(path)
            require_identity(value, revision, binaries)
            if (value.get("schema") != "flux-consummatio-attestation-v1"
                    or value.get("reviewer") != reviewer
                    or value.get("kind") != kind or value.get("status") != "pass"
                    or value.get("unresolved") != []):
                raise ValueError(f"invalid independent evidence attestation: {name}")
            claims = value.get("requirements")
            if not isinstance(claims, dict) or not claims or not set(claims) <= gates.keys():
                raise ValueError(f"attestation must name exact contract requirements: {name}")
            for claim in claims.values():
                if (not isinstance(claim, dict) or claim.get("status") != "pass"
                        or not isinstance(claim.get("finding"), str) or not claim["finding"].strip()
                        or not isinstance(claim.get("reproduction"), str) or not claim["reproduction"].strip()):
                    raise ValueError(f"attestation needs an accepted finding and reproduction: {name}")
        loaded[name] = {**item, "sha256": digest, "resolved_path": path,
                        "claims": value.get("requirements", {}) if kind != "command-log" else {},
                        "support": (value.get("evidence") if kind not in ("command-log", "performance-report")
                                    else None)}
    for name, item in loaded.items():
        if item["kind"] not in ("command-log", "performance-report"):
            support = item["support"]
            if (not isinstance(support, list) or not support
                    or not all(isinstance(n, str) for n in support)
                    or not set(support) <= loaded.keys() or name in support
                    or not any(loaded[n]["kind"] == "command-log" for n in support)):
                raise ValueError(f"attestation needs archived raw supporting evidence: {name}")
    gate_rows = exact_rows(receipt.get("gates"), gates, "gates")
    blocker_rows = exact_rows(receipt.get("blockers"), blockers, "blockers")

    def evidence(row, label):
        names = row.get("evidence")
        if (not isinstance(names, list) or not names or not all(isinstance(n, str) for n in names)
                or len(set(names)) != len(names) or not set(names) <= loaded.keys()):
            raise ValueError(f"{label} requires distinct archived evidence references")
        if not any(loaded[n]["kind"] == "command-log" for n in names):
            raise ValueError(f"{label} requires a raw reproduction/review command log")
        return {loaded[n]["kind"] for n in names}

    for key, gate in gates.items():
        row = gate_rows[key]
        if row.get("status") not in ("pass", "fail", "unqualified"):
            raise ValueError(f"invalid gate verdict: {key}")
        if row["status"] == "pass":
            kinds = evidence(row, key)
            if not set(gate["evidence_kinds"]) <= kinds:
                raise ValueError(f"{key} lacks required evidence kinds")
            for kind in set(gate["evidence_kinds"]) - {"performance-report"}:
                if not any(loaded[n]["kind"] == kind and key in loaded[n]["claims"]
                           for n in row["evidence"]):
                    raise ValueError(f"{key} lacks an independently accepted finding for {kind}")
    for key, blocker in blockers.items():
        row = blocker_rows[key]
        if row.get("status") not in ("open", "closed"):
            raise ValueError(f"invalid blocker verdict: {key}")
        if row["status"] == "closed":
            evidence(row, key)
            if not all(gate_rows[g]["status"] == "pass" for g in blocker["gates"]):
                raise ValueError(f"{key} cannot close with failed or unqualified requirements")
    report["gates"] = list(gate_rows.values())
    report["blockers"] = list(blocker_rows.values())
    report["evidence_accepted"] = (all(g["status"] == "pass" for g in gate_rows.values())
                                   and all(b["status"] == "closed" for b in blocker_rows.values()))
    for name, item in loaded.items():
        if sha256(item["resolved_path"].read_bytes()).hexdigest() != item["sha256"]:
            raise ValueError(f"evidence changed during review: {name}")
    if document(receipt_path)[1] != receipt_hash:
        raise ValueError("review receipt changed during validation")
    # Only transitus.py may issue the actual GO after executing its gates.
    if report["evidence_accepted"]:
        report["reason"] = "D evidence accepted; executable Transitus cutover gate still required."
    else:
        report["reason"] = "Mandatory gates or blocker closures remain unresolved."
    return report


def require_cutover_evidence(path, revision, binaries):
    report = review_evidence(path, revision, binaries)
    if not report["evidence_accepted"]:
        raise ValueError("Consummatio NO-GO: every mandatory gate and blocker must be discharged")
    return report


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate", required=True, help="exact integrated candidate SHA")
    parser.add_argument("--receipt", type=Path, help="independent accepted-evidence receipt")
    args = parser.parse_args(argv)
    report = review_evidence(args.receipt, args.candidate)
    print(json.dumps(report, indent=2, allow_nan=False))
    return 0 if report["evidence_accepted"] else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError, TypeError) as error:
        sys.exit(f"Consummatio evidence rejected: {error}")
