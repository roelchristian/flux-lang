"""Negative controls for the sampled per-case gate; no Flux build required."""
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from transitus_ownership import (AUDIT_PATHS, CASES, MAX_AUDIT_BYTES, expect_owner,
                                  outcome, read_candidate_witness, read_witness, run_case)


def witness(owner, route="cli", *, opt_in=True, paths=(), declined=0):
    has_vm = owner != "hir"
    has_hir = owner != "vm"
    return {
        "schema": 2, "route": route, "backend": owner,
        "image_entries": int(has_vm), "vm_instructions": 4 * has_vm,
        "hir_eval_entries": 7 * has_hir, "hir_root_action_entries": int(has_hir),
        "hir_fallback_entries": 7 * (has_hir and opt_in), "unsupported_entries": declined,
        "paths": dict.fromkeys(sorted(AUDIT_PATHS), 0) | {"scalar": 4 * has_vm} | dict(paths),
    }


class OwnershipTests(unittest.TestCase):
    def setUp(self):
        root = TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.root = Path(root.name)
        self.audit = self.root / "audit.jsonl"

    def write(self, row):
        self.audit.write_text(json.dumps(row) + "\n", encoding="utf-8")

    def test_rejects_duplicate_partial_and_aggregate_records(self):
        row = json.dumps(witness("vm")) + "\n"
        for invalid in (
            row + row,
            row.rstrip("\n"),
            row + "\n",
            row.replace('"schema": 2', '"schema": 2, "schema": 2'),
            row.replace('"scalar": 4', '"scalar": 4, "scalar": 4'),
            row.replace('"image_entries": 1', '"image_entries": true'),
            row.replace('"scalar": 4', '"scalar": NaN'),
            row * MAX_AUDIT_BYTES,
        ):
            with self.subTest(sample=invalid[:100]):
                self.audit.write_text(invalid, encoding="utf-8")
                with self.assertRaises(ValueError):
                    read_witness(self.audit, "cli")

    def test_route_and_actual_counts_must_agree(self):
        self.write(witness("vm", route="profile"))
        with self.assertRaisesRegex(ValueError, "ingress route"):
            read_witness(self.audit, "cli")
        self.write({**witness("mixed"), "backend": "vm"})
        with self.assertRaisesRegex(ValueError, "backend contradicts"):
            read_witness(self.audit, "cli")
        self.write({**witness("vm"), "unsupported_entries": 1})
        with self.assertRaisesRegex(ValueError, "contradictory"):
            read_witness(self.audit, "cli")

    def test_feature_witness_is_required_on_the_actual_execution(self):
        closed, mixed = CASES[0], next(case for case in CASES if case.name == "mixed-strict-fold")
        expect_owner(closed, True, witness("vm", paths=closed.paths))
        with self.assertRaisesRegex(ValueError, "expected vm owner"):
            expect_owner(closed, True, witness("mixed", paths=closed.paths))
        control = witness("hir", opt_in=False, paths=((key, 0) for key, _ in closed.paths))
        expect_owner(closed, False, control)
        control["paths"]["strict_fold_stage_resumes"] = 1
        with self.assertRaisesRegex(ValueError, "staged fold progress on the default"):
            expect_owner(closed, False, control)
        with self.assertRaisesRegex(ValueError, "root_action_constructed"):
            expect_owner(closed, False, witness("hir", opt_in=False, paths=closed.paths))
        half = [witness("mixed", paths=(entry,)) for entry in mixed.paths]
        for row in half:
            with self.assertRaisesRegex(ValueError, "strict_fold"):
                expect_owner(mixed, True, row)
        expect_owner(mixed, True, witness("mixed", paths=mixed.paths))
        fallback = next(case for case in CASES if case.name == "declined-sequence")
        expect_owner(fallback, True, witness("hir", declined=1))
        with self.assertRaisesRegex(ValueError, "decline"):
            expect_owner(fallback, True, witness("hir", declined=0))

    def test_no_effect_means_no_record_not_an_empty_or_none_record(self):
        self.assertIsNone(read_witness(self.audit, None))
        self.audit.touch()
        with self.assertRaisesRegex(ValueError, "non-executing"):
            read_witness(self.audit, None)
        self.audit.unlink()
        with self.assertRaisesRegex(ValueError, "missing"):
            read_witness(self.audit, "cli")

    def test_current_candidate_requires_complete_trace_and_single_case_witness(self):
        case = CASES[0]
        row = witness("vm", paths=case.paths) | {
            "static_unsupported_entries": 0,
            "runtime_unsupported_entries": 0,
            "reference_eval_entries": 0,
            "reference_reentries_refused": 0,
            "reference_audit": "strict",
            "reference_trace": {"version": 1, "limit": 256, "recorded": 0, "dropped": 0,
                                "complete": True, "allocation_failed": False, "entries": []},
        }
        self.write(row)
        self.assertEqual(read_candidate_witness(self.audit, case, "vm")["records"], [row])
        self.write({key: value for key, value in row.items() if key != "reference_trace"})
        with self.assertRaisesRegex(ValueError, "missing reference trace evidence"):
            read_candidate_witness(self.audit, case, "vm")
        self.audit.write_text((json.dumps(row) + "\n") * 2, encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "expected 1 execution records"):
            read_candidate_witness(self.audit, case, "vm")

    def test_phase_durations_are_not_observations(self):
        phases = next(case for case in CASES if case.route == "phases")
        for duration in (1, 100):
            stderr = "".join(f"{label}\t{duration}\n" for label in
                             ("parse_ns", "resolve_ns", "infer_ns", "elaborate_ns", "eval_ns"))
            self.assertEqual(outcome(phases, subprocess.CompletedProcess(
                [], 0, b"", stderr.encode("ascii"))), {})

    def test_each_invocation_gets_a_fresh_sidecar_and_checks_plain_parity(self):
        case = CASES[1]
        observed_paths = []
        observed_dirs = []

        def fake(command, *, env, cwd, **kwargs):
            self.assertEqual(command[1:], ["run-hir", "closed-root.flx"])
            self.assertTrue((cwd / "closed-root.flx").is_file())
            self.assertNotIn(cwd, observed_dirs)
            observed_dirs.append(cwd)
            opt_in = env.get("FLUX_REGISTRUM") == "1"
            path = env.get("FLUX_BACKEND_AUDIT")
            if path:
                trace = Path(path)
                self.assertFalse(trace.exists())
                self.assertEqual(trace.parent, cwd)
                observed_paths.append(trace)
                row = (witness("vm", paths=case.paths) if opt_in else
                       witness("hir", opt_in=False, paths=((key, 0) for key, _ in case.paths)))
                trace.write_text(json.dumps(row) + "\n", encoding="utf-8")
            return subprocess.CompletedProcess(command, 42, b"", b"")

        with patch("transitus_ownership.subprocess.run", side_effect=fake) as mock:
            report = run_case(Path("/unexecuted-test-binary"), case, self.root)
        self.assertEqual(mock.call_count, 8)
        self.assertEqual(len(set(observed_paths)), 4)
        self.assertEqual(len(observed_dirs), 8)
        self.assertEqual(len(report["runs"]), 4)
        self.assertTrue(report["fixture_sha256"])

    def test_audit_cannot_change_the_plain_observation(self):
        case = CASES[0]

        def fake(command, *, env, **kwargs):
            stdout = b"changed\n" if "FLUX_BACKEND_AUDIT" in env else b""
            return subprocess.CompletedProcess(command, 42, stdout, b"")

        with patch("transitus_ownership.subprocess.run", side_effect=fake):
            with self.assertRaisesRegex(ValueError, "ordinary-file.*unexpected status/output"):
                run_case(Path("/unexecuted-test-binary"), case, self.root)

    def test_hir_witness_cannot_claim_vm_returns_or_omit_existing_paths(self):
        row = witness("hir", paths=(("nested_action_returned", 9),))
        self.write(row)
        with self.assertRaisesRegex(ValueError, "VM-exclusive"):
            read_witness(self.audit, "cli")
        row = witness("hir", paths=(("strict_fold_stage_resumes", 2),), declined=1)
        self.write(row)
        with self.assertRaisesRegex(ValueError, "after full image decline"):
            read_witness(self.audit, "cli")
        row = witness("hir", paths=(("packed_matrix_completed", 1),))
        self.write(row)
        self.assertEqual(read_witness(self.audit, "cli"), row)
        del row["paths"]["stream_vm_native_dispatch"]
        self.write(row)
        with self.assertRaisesRegex(ValueError, "path inventory"):
            read_witness(self.audit, "cli")

    def test_fixture_drift_cannot_reuse_a_witness(self):
        case = CASES[0]

        def fake(command, *, cwd, **kwargs):
            (cwd / "closed-root.flx").write_bytes(b"! =>\n    13n\n")
            return subprocess.CompletedProcess(command, 42, b"", b"")

        with patch("transitus_ownership.subprocess.run", side_effect=fake):
            with self.assertRaisesRegex(ValueError, "fixture changed during invocation"):
                run_case(Path("/unexecuted-test-binary"), case, self.root)


if __name__ == "__main__":
    unittest.main()
