"""Guard the route readout against absent, ambiguous or incomplete evidence."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest

from transitus_routes import Probe, audit_summary, metric_rows, observed, probes


def audit_row(route="cli", *, legacy=0, vm=4):
    return {
        "schema": 2, "route": route, "backend": "mixed" if legacy else "vm",
        "image_entries": 1, "vm_instructions": vm,
        "hir_eval_entries": legacy, "hir_root_action_entries": 0,
        "hir_fallback_entries": legacy, "unsupported_entries": 0,
        "paths": {"scalar": vm},
    }


class RouteEvidenceTests(unittest.TestCase):
    def audit(self, text, route="cli"):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "record.jsonl"
            if text is not None:
                path.write_text(text, encoding="utf-8")
            return audit_summary(path, Probe(route, "fixture", (), route))

    def test_missing_partial_and_duplicate_keys(self):
        row = json.dumps(audit_row())
        for bad in (None, row, row[:-1] + ', "vm_instructions":4}\n',
                    row[:-1] + ', "paths":{"scalar":4}}\n'):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.audit(bad)

    def test_audit_cardinality_and_route(self):
        cli = json.dumps(audit_row()) + "\n"
        repl = json.dumps(audit_row("repl")) + "\n"
        self.assertTrue(self.audit(cli)["sampled_vm_only"])
        with self.assertRaises(ValueError):
            self.audit(cli, "profile")
        with self.assertRaises(ValueError):
            self.audit(repl, "repl")
        self.assertTrue(self.audit(repl + repl, "repl")["sampled_vm_only"])

    def test_vm_activity_does_not_mask_acceptance_gaps(self):
        a = json.dumps(audit_row("repl")) + "\n"
        b = json.dumps(audit_row("repl", legacy=3)) + "\n"
        summary = self.audit(a + b, "repl")
        self.assertFalse(summary["sampled_vm_only"])
        self.assertEqual(summary["backends"], {"vm": 1, "mixed": 1})
        self.assertEqual(summary["counts"]["hir_fallback_entries"], 3)

    def test_metric_duplicates_and_missing_keys(self):
        with self.assertRaises(ValueError):
            metric_rows(b"eval_ns\t1\neval_ns\t2\n", ("eval_ns",))
        with self.assertRaises(ValueError):
            metric_rows(b"parse_ns\t1\n", ("eval_ns",))
        self.assertEqual(metric_rows(b"eval_ns\t2\n", ("eval_ns",)), {"eval_ns": 2})

    def test_logical_profile_and_physical_layout_are_distinct(self):
        probe = Probe("profile", "closed", (), "profile", status=42)
        profile = b"Resource profile\nwork_units\t3\ninput_bytes\t0\noutput_bytes\t0\n"
        result = SimpleNamespace(returncode=42, stdout=b"", stderr=profile + b"tracked_peak_bytes\t48\n")
        prior, metrics = observed(probe, result)
        self.assertEqual(metrics["tracked_peak_bytes"], 48)
        result.stderr = profile + b"tracked_peak_bytes\t40\n"
        self.assertEqual(observed(probe, result)[0], prior)
        result.stderr = result.stderr.replace(b"work_units\t3", b"work_units\t4")
        self.assertNotEqual(observed(probe, result)[0], prior)

    def test_checked_cli_shares_audit_label_but_not_command(self):
        closed = [p for p in probes(True) if p.name == "closed"]
        by_route = {p.route: p for p in closed}
        self.assertEqual(by_route["ordinary"].audit_route, "cli")
        self.assertEqual(by_route["checked"].audit_route, "cli")
        self.assertEqual(by_route["checked"].args[0], "run-hir")
        self.assertEqual(by_route["ordinary"].status, 42)
        self.assertEqual(by_route["profile"].status, 42)
        self.assertEqual(by_route["phases"].status, 0)
        self.assertEqual(
            {p.route for p in probes(True) if p.name == "suspended"},
            set(by_route),
        )
        self.assertIn("embedding", {p.route for p in probes(True)})
        self.assertNotIn("embedding", {p.route for p in probes(False)})


if __name__ == "__main__":
    unittest.main()
