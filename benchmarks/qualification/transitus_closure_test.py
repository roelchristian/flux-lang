"""Synthetic schema/control tests, not candidate execution evidence."""

from contextlib import redirect_stdout
from copy import deepcopy
import io
import json
import re
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from transitus import COUNTS, REFERENCE_BOUNDARY, REFERENCE_MODE, REFERENCE_REFUSALS
from transitus_closure import (
    BACKENDS, LEGACY_BRIDGE, POLICIES, ROOT, SCHEMA, SPECS, complete_matrix, contract,
    build_details, environment, expected_cli, fixture_matrix, legacy_bridge_receipt, load_capture, main,
    source_receipt,
)
import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from harness.common import sha256


def entry(number, *, refused=False):
    return {
        "number": number, "parent": None, "expr_id": number, "syntax_id": number,
        "start": 0, "end": 1, "family": "Call",
        "origin": "stream.unary" if refused else "eval",
        "continuation": "stream_cursor" if refused else "none",
        "stage": "root_force", "phase": "callback_execution" if refused else "root_force",
        "owner": "vm" if refused else "hir", "refused": refused,
        "machine": ({"function": 1, "pc": 2, "expr_id": 3, "instruction": "stream.collect",
                     "continuation": "stream_cursor"} if refused else None),
        "hir_dispatches": int(not refused),
        "first_reference_reason": None if refused else "reference_selected",
        "delegate": None,
    }


def trace(entries):
    return {"version": 1, "limit": 256, "recorded": len(entries), "dropped": 0,
            "complete": True, "allocation_failed": False, "entries": entries}


def record(backend):
    counts = dict.fromkeys(COUNTS, 0)
    vm = backend == "vm"
    counts.update(image_entries=int(vm), vm_instructions=11 if vm else 0,
                  hir_eval_entries=0 if vm else 1)
    return {
        **counts, "schema": 2, "route": "profile", "backend": backend,
        "static_unsupported_entries": 0, "runtime_unsupported_entries": 0,
        "paths": {"scalar": counts["vm_instructions"]},
        REFERENCE_MODE: "strict" if vm else "observe", REFERENCE_BOUNDARY: int(not vm),
        REFERENCE_REFUSALS: 0, "reference_trace": trace([] if vm else [entry(1)]),
    }


def observation(fixtures, name, policy, backend):
    spec = SPECS[name]
    audit = record(backend)
    if backend == "vm":
        audit["paths"].update(contract(name, policy))
        audit["startup"] = {f"initializers_{part}": spec.initializers
                            for part in ("entered", "returned", "published")}
    size = len(spec.stdout.encode("utf-8"))
    return {
        "case": name, "optimize": policy, "backend": backend,
        "fixture_sha256": fixtures[name]["fixture_sha256"], "argv": expected_cli(spec, backend),
        "flux_settings": environment(policy, backend), "status": 0, "stdout": spec.stdout,
        "stderr_profile": f"Resource profile\nwork_units\t{spec.work}\ninput_bytes\t0\noutput_bytes\t{size}\n",
        "audit": audit,
    }


def negative():
    audit = record("vm")
    audit.update({
        "route": "cli", "backend": "mixed", "hir_eval_entries": 1, REFERENCE_BOUNDARY: 2,
        REFERENCE_REFUSALS: 1, "reference_trace": trace([entry(1), entry(2, refused=True)]),
    })
    return {
        "argv": [LEGACY_BRIDGE], "fixture_sha256": sha256(ROOT / LEGACY_BRIDGE),
        "flux_settings": {**environment(1, "vm"), "FLUX_REGISTRUM": "1"},
        "status": 1, "stdout": "before\n", "stderr": "strict backend audit refused reference evaluator re-entry",
        "audit": audit,
    }


class ClosureEvidence(unittest.TestCase):
    def setUp(self):
        self.fixtures = fixture_matrix(ROOT)
        self.rows = [observation(self.fixtures, name, policy, backend) for name in SPECS
                     for policy in POLICIES for backend in BACKENDS]

    def matrix(self, rows, **extras):
        return complete_matrix({"observations": rows, **extras}, ROOT, self.fixtures)

    def rejects(self, row, pattern, index=1):
        rows = deepcopy(self.rows)
        rows[index] = row
        report, blockers, _, checked = self.matrix(rows)
        self.assertFalse(checked)
        diagnostics = [*blockers, *(why for item in report for why in item["reasons"].values())]
        self.assertRegex("\n".join(diagnostics), pattern)

    def test_full_synthetic_named_matrix_has_all_six_pairs(self):
        rows, unresolved, control, checked = self.matrix(self.rows)
        self.assertTrue(checked)
        self.assertEqual(unresolved, [])
        self.assertEqual(len(rows), 6)
        self.assertTrue(all(row["status"] == "verified_external_pair" for row in rows))
        self.assertEqual(control["status"], "not_supplied")
        self.assertFalse(control["counts_as_positive_vm_evidence"])

    def test_policy_and_real_backend_cannot_be_inferred_from_timing_or_status(self):
        first_vm = self.rows[1]
        for row, pattern in [
            ({**first_vm, "argv": ["--backend", "default", *first_vm["argv"][2:]]}, "backend/optimizer"),
            ({**first_vm, "flux_settings": {**first_vm["flux_settings"], "FLUX_REGISTRUM": "1"}},
             "backend/optimizer"),
            ({**first_vm, "optimize": False}, "unknown case"),
            ({**first_vm, "backend": "preview"}, "unknown case"),
            ({**first_vm, "status": 1, "stderr_profile": "VM backend cannot own this program entry"},
             "valid source refused"),
            ({**first_vm, "audit": {**first_vm["audit"], "backend": "mixed", "hir_eval_entries": 1}},
             "not VM-only"),
        ]:
            with self.subTest(pattern=pattern):
                self.rejects(row, pattern)

    def test_ownership_and_completion_counts_must_be_observed_and_exact(self):
        first_vm = self.rows[1]
        for patch, pattern in [
            ({"hir_fallback_entries": 1}, "fallback"),
            ({REFERENCE_BOUNDARY: 1, REFERENCE_REFUSALS: 1}, "entered the reference evaluator"),
            ({"reference_trace": None}, "missing reference trace"),
            ({"reference_trace": {"version": 1, "limit": 256, "recorded": 0, "dropped": 0,
                                  "complete": False, "allocation_failed": True, "entries": []}},
             "evidence incomplete"),
            ({"paths": {"scalar": 11, "root_action_forced": 1}}, "root_action_constructed"),
            ({"startup": {}}, "initializers_entered"),
        ]:
            with self.subTest(pattern=pattern):
                self.rejects({**first_vm, "audit": {**first_vm["audit"], **patch}}, pattern)
        other = deepcopy(self.rows[-1])
        other["stdout"] = other["stdout"].replace("0 -0", "0 0")
        self.rejects(other, "non-golden output", len(self.rows) - 1)

    def test_missing_duplicate_unknown_and_unpinned_fixture_never_qualify(self):
        self.assertFalse(self.matrix(self.rows[:-1])[-1])
        self.assertFalse(self.matrix(self.rows + [self.rows[-1]])[-1])
        self.assertFalse(self.matrix(self.rows + [{**self.rows[-1], "case": "extra"}])[-1])
        self.rejects({**self.rows[1], "fixture_sha256": "0" * 64}, "fixture digest")
        self.rejects({**self.rows[1], "stderr_profile": self.rows[1]["stderr_profile"].replace("163", "0")},
                     "work_units")

    def test_existing_legacy_bridge_refusal_is_negative_only_not_an_injected_run(self):
        row = negative()
        result = legacy_bridge_receipt(row, ROOT)
        self.assertFalse(result["counts_as_positive_vm_evidence"])
        self.assertEqual(result["refusals"], 1)
        evidence = self.matrix(self.rows, legacy_bridge_negative=row)
        self.assertTrue(evidence[-1])
        for mutation in ("two_refusals", "wrong_instruction", "replayed_output", "truncated"):
            broken = deepcopy(row)
            audit = broken["audit"]
            if mutation == "two_refusals":
                audit[REFERENCE_BOUNDARY] += 1
                audit[REFERENCE_REFUSALS] += 1
                audit["reference_trace"]["entries"].append(entry(3, refused=True))
                audit["reference_trace"]["recorded"] += 1
            elif mutation == "wrong_instruction":
                audit["reference_trace"]["entries"][1]["machine"]["instruction"] = "call.direct"
            elif mutation == "replayed_output":
                broken["stdout"] += "before\n"
            else:
                audit["reference_trace"]["entries"].pop()
                audit["reference_trace"].update(limit=1, recorded=1, dropped=1, complete=False)
            with self.subTest(mutation=mutation):
                self.assertFalse(self.matrix(self.rows, legacy_bridge_negative=broken)[-1])

    def test_b13_named_contract_requires_activation_only_when_optimized(self):
        self.assertFalse(self.matrix(self.rows, staged_contract="b13-retained-negate")[-1])
        for row in self.rows:
            if row["case"] == "staged-once-generic" and row["backend"] == "vm":
                row["audit"]["paths"].update(
                    contract(row["case"], row["optimize"], "b13-retained-negate"),
                )
        self.assertTrue(self.matrix(self.rows, staged_contract="b13-retained-negate")[-1])
        self.assertFalse(self.matrix(self.rows)[-1])

    def test_root_driver_only_is_not_hir_node_evidence(self):
        row = next(r for r in self.rows if r["backend"] == "hir")
        row["audit"]["hir_eval_entries"] = 0
        row["audit"]["hir_root_action_entries"] = 1
        captured = row["audit"]["reference_trace"]["entries"][0]
        captured["hir_dispatches"] = 0
        captured["first_reference_reason"] = None
        self.assertFalse(self.matrix(self.rows)[-1])

    def test_source_binding_and_duplicate_json_fail_closed(self):
        envelope = {"schema": SCHEMA, "candidate_revision": "a" * 40,
                    "binary_sha256": "b" * 64, "build_receipt_sha256": "c" * 64,
                    "observations": []}
        source_receipt(envelope, "a" * 40, "b" * 64, "c" * 64)
        with self.assertRaises(ValueError):
            source_receipt(envelope, "d" * 40, "b" * 64, "c" * 64)
        with TemporaryDirectory() as directory:
            file = Path(directory) / "rejected.json"
            file.write_text('{"source":"good","source":"forged"}', encoding="ascii")
            with self.assertRaisesRegex(ValueError, "duplicate"):
                load_capture(file)

    def test_release_receipt_and_scope_current_audit_keys(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "build.json"
            valid = {
                "schema": "flux-ferrum-build-v1", "binary_sha256": "b" * 64,
                "revision": "a" * 40, "cargo_lock_sha256": "c" * 64,
                "profile": "release", "locked": True, "clean": True, "rustflags": [],
                "rustc_vv": "rustc 1.85.0\nrelease: 1.85.0", "cargo_version": "cargo 1.85",
                "target": "x86_64-unknown-linux-gnu", "cargo_features": ["backend-audit"],
            }
            path.write_text(json.dumps(valid), encoding="ascii")
            self.assertEqual(build_details(path, "b" * 64, "a" * 40), valid)
            with self.assertRaises(ValueError):
                build_details(path, "d" * 64, "a" * 40)
            with self.assertRaises(ValueError):
                build_details(path, "b" * 64, "d" * 40)
            path.write_text(json.dumps({**valid, "cargo_features": []}), encoding="ascii")
            with self.assertRaises(ValueError):
                build_details(path, "b" * 64, "a" * 40)

        audit = (ROOT / "src" / "runtime" / "engine" / "audit.rs").read_text(encoding="utf-8")
        base = audit.split('"paths": {', 1)[1].split("},", 1)[0]
        extended = audit.split("for (path, count) in [", 1)[1].split("] {", 1)[0]
        keys = set(re.findall(r'"([a-z0-9_]+)"\s*:\s*metrics\.', base))
        keys.update(re.findall(r'"([a-z0-9_]+)",\s*metrics\.', extended))
        for name in SPECS:
            self.assertFalse(contract(name, 1).keys() - keys)

    def test_dry_run_is_explicitly_unresolved_and_reads_actual_inventory(self):
        output = io.StringIO()
        with redirect_stdout(output):
            status = main(["--dry-run"])
        report = json.loads(output.getvalue())
        self.assertEqual(status, 1)
        self.assertTrue(report["dry_run"])
        self.assertFalse(report["execution_performed"])
        self.assertFalse(report["cutover_eligible"])
        self.assertEqual(report["production_execution_closure"], "unresolved")
        self.assertEqual(report["named_status"], "unresolved")
        self.assertEqual(len(report["named_pairs"]), 6)
        self.assertIn("query-owned", report["static_inventory"]["reviewed_scope_boundaries"])


if __name__ == "__main__":
    unittest.main()
