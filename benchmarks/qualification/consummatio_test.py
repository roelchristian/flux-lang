"""Adversarial tests of evidence validation, not release qualification receipts."""

from copy import deepcopy
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from consummatio import (acceptance_contract, document, require_cutover_evidence,
                         review_evidence)
from transitus import CENSUS, ORACLE, verify_receipt

REV = "a" * 40
BINARIES = dict(zip(("reference", "candidate", "reference_probe", "candidate_probe"),
                    (char * 64 for char in "1234")))


def fixture(root):
    _, gates, blockers, contract_hash, register_hash = acceptance_contract()
    identity = {"candidate_revision": REV, "binaries": deepcopy(BINARIES)}
    kinds = {kind for gate in gates.values() for kind in gate["evidence_kinds"]}
    artifacts = {}
    for kind in sorted(kinds | {"command-log"}):
        path = root / f"{kind}.json"
        value = {"schema": "flux-consummatio-attestation-v1", **identity,
                 "kind": kind, "reviewer": "independent-reviewer",
                 "status": "pass", "unresolved": [], "evidence": ["command-log"],
                 "requirements": {key: {"status": "pass", "finding": "synthetic test finding",
                                         "reproduction": "synthetic test command"}
                                  for key in gates}}
        path.write_text(json.dumps(value) if kind != "command-log" else "Synthetic test log\n")
        artifacts[kind] = {**identity, "kind": kind, "path": path.name,
                           "sha256": sha256(path.read_bytes()).hexdigest()}
    receipt = {"schema": "flux-consummatio-review-v1", **identity,
               "contract_sha256": contract_hash, "blocker_register_sha256": register_hash,
               "implementation_authors": ["implementation-agent"],
               "reviewer": "independent-reviewer", "artifacts": artifacts,
               "gates": [{"id": key, "status": "pass", "evidence": [*gate["evidence_kinds"], "command-log"]}
                         for key, gate in gates.items()],
               "blockers": [{"id": key, "status": "closed", "evidence": ["source-review", "command-log"]}
                            for key in blockers]}
    path = root / "review.json"
    path.write_text(json.dumps(receipt))
    return receipt, path


class ConsummatioTests(unittest.TestCase):
    def test_missing_evidence_is_no_go_for_every_gate(self):
        report = review_evidence(None, REV)
        self.assertEqual(report["verdict"], "NO-GO")
        self.assertFalse(report["evidence_accepted"])
        self.assertEqual(len(report["gates"]), 12)
        self.assertTrue(all(g["status"] == "unqualified" for g in report["gates"]))
        self.assertEqual({b["id"] for b in report["blockers"]}, set(acceptance_contract()[2]))
        with self.assertRaisesRegex(ValueError, "NO-GO"):
            require_cutover_evidence(None, REV, BINARIES)

    def test_all_external_evidence_cannot_skip_executable_gate(self):
        with TemporaryDirectory() as tmp, patch("transitus_perf.validate_qualification_report") as perf:
            _, path = fixture(Path(tmp))
            report = require_cutover_evidence(path, REV, BINARIES)
            self.assertTrue(report["evidence_accepted"])
            self.assertEqual(report["verdict"], "NO-GO")
            self.assertFalse(report["cutover_eligible"])
            perf.assert_called_once()

    def test_performance_summary_pass_is_not_trusted(self):
        with TemporaryDirectory() as tmp:
            _, path = fixture(Path(tmp))
            with self.assertRaises(ValueError):
                review_evidence(path, REV, BINARIES)

    def test_candidate_contract_binary_and_reviewer_mismatch_rejected(self):
        mutations = [
            lambda r: r.update(candidate_revision="b" * 40),
            lambda r: r.update(contract_sha256="f" * 64),
            lambda r: r.update(blocker_register_sha256="f" * 64),
            lambda r: r.update(reviewer=" Implementation-Agent "),
            lambda r: r.update(implementation_authors=[]),
            lambda r: r["binaries"].update(candidate="f" * 64),
            lambda r: r["artifacts"]["source-review"].update(candidate_revision="b" * 40),
            lambda r: r["artifacts"]["source-review"].update(sha256="f" * 64),
        ]
        for mutate in mutations:
            with self.subTest(mutate=mutate), TemporaryDirectory() as tmp, \
                    patch("transitus_perf.validate_qualification_report"):
                receipt, path = fixture(Path(tmp))
                mutate(receipt)
                path.write_text(json.dumps(receipt))
                with self.assertRaises(ValueError):
                    review_evidence(path, REV, deepcopy(BINARIES))

    def test_every_gate_and_blocker_must_be_named_once(self):
        for key in ("gates", "blockers"):
            for mutation in ("missing", "duplicate", "unknown"):
                with self.subTest(key=key, mutation=mutation), TemporaryDirectory() as tmp, \
                        patch("transitus_perf.validate_qualification_report"):
                    receipt, path = fixture(Path(tmp))
                    if mutation == "missing":
                        receipt[key].pop()
                    elif mutation == "duplicate":
                        receipt[key].append(receipt[key][0])
                    else:
                        receipt[key][0]["id"] = "uncontracted"
                    path.write_text(json.dumps(receipt))
                    with self.assertRaises(ValueError):
                        review_evidence(path, REV)

    def test_one_failed_or_unqualified_gate_blocks_even_with_eleven_passes(self):
        for status in ("fail", "unqualified"):
            with self.subTest(status=status), TemporaryDirectory() as tmp, \
                    patch("transitus_perf.validate_qualification_report"):
                receipt, path = fixture(Path(tmp))
                receipt["gates"][-1]["status"] = status
                # Keep the corresponding blocker open, otherwise the closure
                # itself is inconsistent and must be rejected.
                _, _, registered, _, _ = acceptance_contract()
                for blocker in receipt["blockers"]:
                    if receipt["gates"][-1]["id"] in registered[blocker["id"]]["gates"]:
                        blocker["status"] = "open"
                path.write_text(json.dumps(receipt))
                self.assertFalse(review_evidence(path, REV)["evidence_accepted"])

    def test_one_open_blocker_prevents_acceptance(self):
        with TemporaryDirectory() as tmp, patch("transitus_perf.validate_qualification_report"):
            receipt, path = fixture(Path(tmp))
            receipt["blockers"][0]["status"] = "open"
            path.write_text(json.dumps(receipt))
            self.assertFalse(review_evidence(path, REV)["evidence_accepted"])

    def test_unrelated_attestations_and_missing_command_logs_do_not_count(self):
        for mutate in (
            lambda r: r["gates"][0].update(evidence=["source-review", "command-log"]),
            lambda r: r["gates"][0].update(evidence=["ownership-report"]),
            lambda r: r["gates"][0].update(evidence=["ownership-report", "missing"]),
            lambda r: r["gates"][0].update(evidence=[]),
        ):
            with TemporaryDirectory() as tmp, patch("transitus_perf.validate_qualification_report"):
                receipt, path = fixture(Path(tmp))
                mutate(receipt)
                path.write_text(json.dumps(receipt))
                with self.assertRaises(ValueError):
                    review_evidence(path, REV)

    def test_duplicate_keys_and_non_finite_numbers_rejected(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "invalid.json"
            for raw in ('{"status":"fail","status":"pass"}', '{"n":NaN}', '[]'):
                path.write_text(raw)
                with self.assertRaises(ValueError):
                    document(path)

    def test_existing_cutover_receipt_cannot_bypass_consummatio(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "legacy.json"
            path.write_text(json.dumps({"schema": 1, "reference_revision": ORACLE,
                "candidate_revision": REV, "profile": "release", "rust_toolchain": "1.85.0",
                "binaries": BINARIES, "production_census": dict.fromkeys(CENSUS, "complete"),
                "unsupported": []}))
            with self.assertRaisesRegex(ValueError, "Consummatio"):
                verify_receipt(SimpleNamespace(receipt=path), BINARIES)


if __name__ == "__main__":
    unittest.main()
