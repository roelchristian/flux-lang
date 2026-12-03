"""Fast tests of the acceptance gate itself; run with python3 -B benchmarks/transitus_test.py."""

from pathlib import Path
from tempfile import TemporaryDirectory
import json
import unittest

from transitus import read_audit


def valid():
    return {
        "schema": 2, "route": "cli", "backend": "vm", "image_entries": 1, "vm_instructions": 10,
        "hir_eval_entries": 0, "hir_fallback_entries": 0, "hir_root_action_entries": 0,
        "unsupported_entries": 0,
        "paths": {"scalar": 1, "native_kernel": 2},
    }


class GateTests(unittest.TestCase):
    def check(self, rows, *, route="cli", required=("scalar",), strict=True):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "audit.jsonl"
            if rows is not None:
                path.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="ascii")
            return read_audit(path, route, required, strict=strict)

    def test_positive_attribution(self):
        row = self.check([valid()])
        self.assertEqual(row["executions"], 1)
        self.assertEqual(row["paths"], {"scalar": 1, "native_kernel": 2})
        self.assertEqual(row["backends"], {"vm": 1})

    def test_missing_attribution_and_unexercised_paths(self):
        for rows in [None, [], [True], [{**valid(), "paths": {"scalar": 0}}]]:
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                self.check(rows)
        with self.assertRaises(ValueError):
            self.check([valid()], required=("native_callback",))

    def test_positive_vm_counts_do_not_excuse_evaluator_or_fallback(self):
        for name in ("hir_eval_entries", "hir_fallback_entries", "unsupported_entries"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.check([{**valid(), name: 1}])

    def test_root_action_driver_is_not_vm_execution(self):
        row = {**valid(), "backend": "mixed", "hir_root_action_entries": 1}
        self.assertEqual(self.check([row], strict=False)["counts"]["hir_root_action_entries"], 1)
        self.assertEqual(self.check([row], strict=False)["counts"]["hir_eval_entries"], 0)
        with self.assertRaises(ValueError):
            self.check([row])

    def test_every_execution_must_have_a_vm_image(self):
        good = {**valid(), "route": "repl"}
        bad = {**good, "vm_instructions": 0}
        for rows in ([good], [good, good, good], [good, bad],
                     [good, {**good, "hir_fallback_entries": 1}]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                self.check(rows, route="repl")
        self.assertEqual(self.check([good, good], route="repl")["executions"], 2)

    def test_preview_reports_valid_mixed_observations_without_proof(self):
        row = {**valid(), "backend": "mixed", "hir_eval_entries": 2, "hir_fallback_entries": 1}
        summary = self.check([row], strict=False)
        self.assertEqual(summary["backends"], {"mixed": 1})
        self.assertEqual(summary["counts"]["hir_fallback_entries"], 1)
        with self.assertRaises(ValueError):
            self.check([row])
        with self.assertRaises(ValueError):
            self.check([{**row, "backend": "vm"}], strict=False)

    def test_false_or_stale_attribution_is_rejected(self):
        for values in ({"route": "profile"}, {"schema": True}, {"image_entries": False},
                       {"vm_instructions": -1}, {"backend": "hir"}):
            with self.subTest(values=values), self.assertRaises(ValueError):
                self.check([{**valid(), **values}])


if __name__ == "__main__":
    unittest.main()
