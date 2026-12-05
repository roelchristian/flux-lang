"""Typed generation, discrepancy reduction and fail-closed protocol regressions."""

from contextlib import redirect_stdout
from copy import deepcopy
import io
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import consummatio_semantics as semantics


def observations():
    return {backend: {route: {
        "status": 0, "stdout_base64": semantics.encoded(b"begin\n0\nend\n"),
        "stderr_base64": "" if route == "cli" else semantics.encoded(b"Resource profile\n"),
        "audit": {"logical_charges": {"work_units": 24, "input_bytes": 0, "output_bytes": 12}},
        **({"profile": {"work_units": 24, "input_bytes": 0, "output_bytes": 12}}
           if route == "profile" else {}),
    } for route in ("cli", "profile")} for backend in ("hir", "vm")}


class GrammarTests(unittest.TestCase):
    def test_seed_depth_and_types_are_deterministic(self):
        left = [program.source() for program in semantics.corpus(19, 100, 3)]
        self.assertEqual(left, [program.source() for program in semantics.corpus(19, 100, 3)])
        self.assertNotEqual(left, [program.source() for program in semantics.corpus(20, 100, 3)])
        types = {program.expr.ty for program in semantics.corpus(19, 48, 3)}
        self.assertEqual(types, set(semantics.TYPES))
        for program in semantics.corpus(99, 200, 3):
            self.assertLessEqual(program.expr.size(), 40)

    def test_ill_typed_nodes_are_rejected(self):
        z, b = semantics.literal("z"), semantics.literal("b")
        for args in (("binary", "z", (b, z), "+"), ("compare", "b", (b, z), "="),
                     ("if", "z", (z, z, z)), ("map", "[z]", (z, b)),
                     ("sequence", "[z]", (b,)), ("some", "?z", (b,)),
                     ("unwrap", "z", (z,))):
            with self.subTest(args=args), self.assertRaises(ValueError):
                semantics.Expr(*args)

    def test_compositions_include_every_grammar_operation(self):
        nodes = {node.op for program in semantics.corpus(41, 300, 3) for node in program.expr.walk()}
        self.assertEqual(nodes, {"literal", "binary", "compare", "if", "first", "field",
                                 "sequence", "closure-call", "map", "fold", "some", "unwrap"})

    def test_optional_empty_and_closure_headers_are_typed(self):
        expr = semantics.Expr("map", "[z]", (semantics.literal("z"), semantics.literal("[z]")))
        source = semantics.Program("test", "value", expr).source()
        self.assertIn("empty:[z] := []", source)
        self.assertIn("factory(bias:z):z -> z", source)
        optional = semantics.Program("optional", "value", semantics.literal("?z")).source()
        self.assertIn("absent:?z := ?0", optional)
        self.assertNotIn(" : ?z)", optional)

    def test_shrinks_are_smaller_and_preserve_types(self):
        count = 0
        for program in semantics.corpus(31, 100, 3):
            for candidate in semantics.shrinks(program.expr):
                self.assertEqual(candidate.ty, program.expr.ty)
                self.assertLess((candidate.size(), len(candidate.render())),
                                (program.expr.size(), len(program.expr.render())))
                count += 1
        self.assertGreater(count, 100)

    def test_minimization_keeps_the_trigger_and_honors_attempt_budget(self):
        z = semantics.literal("z")
        inner = semantics.Expr("closure-call", "z", (z, z))
        root = semantics.Expr("binary", "z", (inner, inner), "+")
        program = semantics.Program("test", "repeated-force", root)
        seen = []
        def reproduces(candidate):
            seen.append(candidate)
            return any(node.op == "closure-call" for node in candidate.expr.walk())
        minimized, attempts = semantics.minimize(program, reproduces, 20)
        self.assertEqual(minimized.family, "repeated-force")
        self.assertEqual(minimized.expr.op, "closure-call")
        self.assertLessEqual(attempts, 20)
        self.assertEqual(attempts, len(seen))
        unchanged, attempts = semantics.minimize(program, reproduces, 0)
        self.assertEqual(unchanged, program)
        self.assertEqual(attempts, 0)


class ComparisonTests(unittest.TestCase):
    def test_values_and_logical_profiles_match(self):
        self.assertEqual(semantics.compare(observations()), [])

    def test_representation_and_order_are_compared_as_bytes(self):
        for output in (b"begin\n-0\nend\n", b"begin\n0.00\nend\n", b"end\n0\nbegin\n"):
            rows = observations()
            rows["vm"]["cli"]["stdout_base64"] = semantics.encoded(output)
            self.assertIn("cli:stdout_base64", semantics.compare(rows))

    def test_source_attribution_is_not_normalized_away(self):
        rows = observations()
        for backend in rows:
            for route in rows[backend]:
                rows[backend][route]["status"] = 1
                rows[backend][route]["stderr_base64"] = semantics.encoded(b"fixture.flx:3:2: division by zero\n")
        rows["vm"]["cli"]["stderr_base64"] = semantics.encoded(b"fixture.flx:4:2: division by zero\n")
        self.assertIn("cli:diagnostics", semantics.compare(rows))

    def test_equal_refusals_and_missing_profiles_do_not_pass(self):
        rows = observations()
        for backend in rows:
            rows[backend]["cli"]["audit_error"] = "no audited execution"
            del rows[backend]["profile"]["profile"]
        issues = semantics.compare(rows)
        self.assertIn("cli:ownership", issues)
        self.assertIn("profile:missing-logical-counters", issues)

    def test_logical_work_and_io_are_exact_but_physical_allocations_may_differ(self):
        for key in semantics.RESOURCE_KEYS:
            rows = observations()
            rows["vm"]["profile"]["profile"][key] += 1
            self.assertIn(f"profile:{key}", semantics.compare(rows))
        rows = observations()
        rows["hir"]["profile"]["profile"]["tracked_peak_bytes"] = 1
        rows["vm"]["profile"]["profile"]["tracked_peak_bytes"] = 2
        self.assertEqual(semantics.compare(rows), [])

    def test_fault_charges_must_match_and_be_complete(self):
        rows = observations()
        for routes in rows.values():
            for row in routes.values():
                row.update(status=1, stderr_base64=semantics.encoded(b"division by zero"))
                row.pop("profile", None)
        self.assertEqual(semantics.compare(rows), [])
        for value, issue in ((25, "cli:audit:work_units"),
                             (True, "cli:audit:missing-logical-counters"),
                             (-1, "cli:audit:missing-logical-counters")):
            rows["vm"]["cli"]["audit"]["logical_charges"]["work_units"] = value
            self.assertIn(issue, semantics.compare(rows))
        del rows["vm"]["cli"]["audit"]["logical_charges"]
        self.assertIn("cli:audit:missing-logical-counters", semantics.compare(rows))

    def test_partial_timeout_never_passes(self):
        rows = observations()
        rows["vm"]["cli"] = {"timeout": True}
        self.assertIn("cli:timeout", semantics.compare(rows))

    def test_cli_profile_execution_drift_is_a_discrepancy(self):
        rows = observations()
        rows["vm"]["profile"]["status"] = 9
        self.assertIn("vm:profile-changed-execution", semantics.compare(rows))


def historical_receipt(binary):
    return {"schema": "flux-ferrum-build-v1", "revision": semantics.ORACLE,
            "binary_sha256": semantics.digest(binary), "cargo_lock_sha256": "a" * 64,
            "rustc_vv": f"rustc 1.85.0 (4d91de4e4 2025-02-17)\ncommit-hash: {semantics.RUST_COMMIT}\nrelease: 1.85.0\nhost: x86_64-unknown-linux-gnu",
            "cargo_version": "cargo 1.85.0 (d73d2caf9 2024-12-31)",
            "target": "x86_64-unknown-linux-gnu", "profile": "release", "locked": True,
            "clean": True, "rustflags": [], "cargo_features": []}


class HistoricalTests(unittest.TestCase):
    def test_historical_identity_requires_actual_pinned_clean_release_receipt(self):
        binary = Path("/bin/true")
        with TemporaryDirectory() as temp:
            path = Path(temp) / "receipt.json"
            valid = historical_receipt(binary)
            path.write_text(json.dumps(valid))
            identity = semantics.historical_identity(binary, path, "b" * 64)
            self.assertEqual(identity["build"]["revision"], semantics.ORACLE)
            for mutation in ({"revision": "a" * 40}, {"binary_sha256": "b" * 64},
                             {"clean": False}, {"locked": False}, {"profile": "debug"},
                             {"cargo_features": ["backend-audit"]}, {"rustc_vv": "rustc 1.86.0"},
                             {"cargo_version": "cargo 1.86.0"}):
                with self.subTest(mutation=mutation), self.assertRaises(ValueError):
                    path.write_text(json.dumps({**valid, **mutation}))
                    semantics.historical_identity(binary, path, "b" * 64)
            path.write_text(json.dumps(valid))
            with self.assertRaises(ValueError):
                semantics.historical_identity(binary, path, semantics.digest(binary))

    def test_historical_cli_uses_no_modern_backend_or_audit_flags(self):
        result = subprocess.CompletedProcess([], 0, b"0\n", b"")
        with TemporaryDirectory() as temp, patch.object(semantics.subprocess, "run", return_value=result) as run:
            directory = Path(temp)
            row = semantics.invoke_historical(Path("/oracle"), "cli", directory / "test.flx",
                                              directory, 0, {}, 1)
            self.assertEqual(row["command"], ["/oracle", "test.flx"])
            self.assertNotIn("FLUX_BACKEND", run.call_args.kwargs["env"])
            self.assertNotIn("FLUX_BACKEND_AUDIT", run.call_args.kwargs["env"])
            self.assertNotIn("FLUX_REGISTRUM", run.call_args.kwargs["env"])
            self.assertNotIn("audit_error", row)

    def test_old_frontend_rejection_is_unqualified_and_never_compared_as_execution(self):
        current = observations()
        def invoke(_, backend, route, *args):
            return current[backend][route]
        admitted = subprocess.CompletedProcess([], 0, b"", b"")
        unsupported = subprocess.CompletedProcess([], 1, b"", b"old frontend rejects this input")
        with patch.object(semantics.subprocess, "run", side_effect=[admitted, unsupported]), patch.object(semantics, "invoke", side_effect=invoke), patch.object(semantics, "invoke_historical") as historical:
            row = semantics.evaluate(Path("/binary"), next(semantics.corpus(1, 1, 0)), 0, None, 1,
                                     {"binary": Path("/oracle")})
            self.assertEqual(row["status"], "unqualified")
            self.assertIn("historical:unsupported-input", row["issues"])
            self.assertEqual(row["historical_admission"]["status"], 1)
            historical.assert_not_called()

    def test_historical_representation_diagnostics_and_charges_are_not_normalized(self):
        current = observations()
        current["historical"] = deepcopy(current["hir"])
        self.assertEqual(semantics.historical_comparison(current), [])
        current["historical"]["profile"]["profile"]["work_units"] += 1
        self.assertIn("historical:profile:work_units", semantics.historical_comparison(current))
        current["historical"]["cli"]["stdout_base64"] = semantics.encoded(b"begin\n-0\nend\n")
        self.assertIn("historical:cli:stdout_base64", semantics.historical_comparison(current))
        current["historical"]["cli"]["stderr_base64"] = semantics.encoded(b"different.flx:1:2: error")
        self.assertIn("historical:cli:diagnostics", semantics.historical_comparison(current))

    def test_missing_profile_and_timeout_cannot_pass_historical_comparison(self):
        current = observations()
        current["historical"] = deepcopy(current["hir"])
        del current["historical"]["profile"]["profile"]
        self.assertIn("historical:profile:missing-logical-counters", semantics.historical_comparison(current))
        current["historical"]["cli"] = {"timeout": True}
        self.assertIn("historical:cli:timeout", semantics.historical_comparison(current))

    def test_historical_artifact_or_receipt_change_is_unqualified(self):
        binary = Path("/bin/false")
        passing = {"status": "pass", "issues": [], "observations": observations()}
        with TemporaryDirectory() as temp, redirect_stdout(io.StringIO()), patch.object(semantics, "checkout_identity", return_value={"revision": "a" * 40}):
            path = Path(temp) / "historical.json"
            path.write_text(json.dumps(historical_receipt(binary)))
            def mutate(*args):
                path.write_text(path.read_text() + " ")
                return passing
            with patch.object(semantics, "evaluate", side_effect=mutate):
                out = Path(temp) / "evidence"
                result = semantics.main(["--binary", "/bin/true", "--historical-binary", str(binary),
                                         "--historical-build-receipt", str(path), "--out", str(out),
                                         "--cases", "1", "--work-cutoffs"])
            summary = json.loads((out / "summary.json").read_text())
            self.assertEqual(result, 1)
            self.assertTrue(summary["historical_changed"])
            self.assertFalse(summary["release_qualification"])
            self.assertEqual(summary["status"], "unqualified")


class RunnerTests(unittest.TestCase):
    def test_reliable_forbidden_counter_is_failure_but_invalid_counter_is_not_inferred(self):
        valid = {"schema": 2, "route": "cli", "backend": "none", "image_entries": 0,
                 "vm_instructions": 0, "hir_eval_entries": 0, "hir_fallback_entries": 0,
                 "hir_root_action_entries": 0, "unsupported_entries": 1, "paths": {"scalar": 0},
                 "static_unsupported_entries": 1, "runtime_unsupported_entries": 0,
                 "reference_audit": "strict", "reference_eval_entries": 0, "reference_reentries_refused": 0}
        with TemporaryDirectory() as temp:
            directory = Path(temp)
            for row, expected in ((valid, True), ({**valid, "unsupported_entries": "1"}, False),
                                  ({**valid, "schema": 99}, False),
                                  ({**valid, "backend": "vm", "image_entries": 1, "vm_instructions": 2,
                                    "static_unsupported_entries": 0, "runtime_unsupported_entries": 1,
                                    "paths": {"scalar": 2}}, True),
                                  ({**valid, "static_unsupported_entries": None}, False),
                                  ({**valid, "runtime_unsupported_entries": 1}, False)):
                def run(command, **kwargs):
                    Path(kwargs["env"]["FLUX_BACKEND_AUDIT"]).write_text(json.dumps(row) + "\n")
                    return subprocess.CompletedProcess(command, 1, b"", b"refusal")
                with self.subTest(row=row), patch.object(semantics.subprocess, "run", side_effect=run):
                    observation = semantics.invoke(Path("/binary"), "vm", "cli", directory / "main.flx",
                                                   directory, 0, {}, 1)
                    self.assertEqual(bool(observation.get("audit_violation")), expected)

    def test_equal_values_with_missing_audits_or_profiles_are_unqualified(self):
        for missing in ("audit", "profile"):
            rows = observations()
            if missing == "audit":
                for routes in rows.values():
                    for row in routes.values():
                        row["audit_error"] = "absent proof"
            else:
                del rows["vm"]["profile"]["profile"]
            def invoke(_, backend, route, *args):
                return rows[backend][route]
            with self.subTest(missing=missing), patch.object(semantics.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, b"", b"")), patch.object(semantics, "invoke", side_effect=invoke):
                result = semantics.evaluate(Path("/binary"), next(semantics.corpus(1, 1, 0)), 0, None, 1)
                self.assertEqual(result["status"], "unqualified")
                self.assertEqual(result["evidence_status"], "unqualified")
                self.assertTrue(result["unqualified_evidence"])

    def test_observed_failure_and_missing_evidence_remain_visible_together(self):
        rows = observations()
        rows["vm"]["cli"]["stdout_base64"] = semantics.encoded(b"wrong value\n")
        rows["vm"]["cli"]["audit_error"] = "absent proof"
        def invoke(_, backend, route, *args):
            return rows[backend][route]
        with patch.object(semantics.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, b"", b"")), patch.object(semantics, "invoke", side_effect=invoke):
            result = semantics.evaluate(Path("/binary"), next(semantics.corpus(1, 1, 0)), 0, None, 1)
        self.assertEqual(result["status"], "fail")
        self.assertEqual(result["evidence_status"], "unqualified")
        self.assertIn("cli:stdout_base64", result["issues"])
        self.assertIn("vm:cli:audit", result["unqualified_evidence"])

    def test_missing_audit_and_invalid_profile_are_preserved_as_errors(self):
        result = subprocess.CompletedProcess([], 0, b"value\n", b"not a profile\n")
        with TemporaryDirectory() as temp, patch.object(semantics.subprocess, "run", return_value=result):
            directory = Path(temp)
            row = semantics.invoke(Path("/binary"), "vm", "profile", directory / "test.flx",
                                   directory, 0, {}, 1)
        self.assertIn("audit_error", row)
        self.assertIn("profile_error", row)
        self.assertEqual(row["stderr_base64"], semantics.encoded(result.stderr))

    def test_requested_hir_is_rejected_unless_it_positively_executes_independently(self):
        valid = {"backend": "hir", "reference_audit": "observe", "reference_eval_entries": 1,
                 "reference_reentries_refused": 0, "image_entries": 0, "vm_instructions": 0,
                 "hir_fallback_entries": 0, "unsupported_entries": 0,
                 "static_unsupported_entries": 0, "runtime_unsupported_entries": 0}
        invalid = ({"backend": "vm"}, {"reference_eval_entries": 0}, {"vm_instructions": 1},
                   {"image_entries": 1}, {"reference_reentries_refused": 1},
                   {"hir_fallback_entries": 1}, {"unsupported_entries": 1},
                   {"reference_audit": "strict"})
        result = subprocess.CompletedProcess([], 0, b"value\n", b"")
        with TemporaryDirectory() as temp:
            directory = Path(temp)
            for mutation in invalid:
                with self.subTest(mutation=mutation), patch.object(semantics.subprocess, "run", return_value=result), patch.object(semantics, "read_audit", return_value={"records": [{**valid, **mutation}]}):
                    row = semantics.invoke(Path("/binary"), "hir", "cli", directory / "test.flx",
                                           directory, 0, {}, 1)
                    self.assertIn("audit_error", row)

    def test_vm_trace_incompleteness_cannot_pass(self):
        result = subprocess.CompletedProcess([], 0, b"value\n", b"")
        audit = {"unsupported_entries": 0, "static_unsupported_entries": 0, "runtime_unsupported_entries": 0}
        with TemporaryDirectory() as temp, patch.object(semantics.subprocess, "run", return_value=result), patch.object(semantics, "read_audit", return_value={"records": [audit]}), patch.object(semantics, "validate_reference_trace", side_effect=ValueError("truncated trace")):
            directory = Path(temp)
            row = semantics.invoke(Path("/binary"), "vm", "cli", directory / "test.flx",
                                   directory, 0, {}, 1)
        self.assertEqual(row["audit_error"], "truncated trace")

    def test_generator_admission_failure_is_unqualified_before_execution(self):
        result = subprocess.CompletedProcess([], 1, b"", b"type error")
        with patch.object(semantics.subprocess, "run", return_value=result), patch.object(semantics, "invoke") as invoke:
            observation = semantics.evaluate(Path("/binary"), next(semantics.corpus(1, 1, 0)), 0, None, 1)
        self.assertEqual(observation["status"], "unqualified")
        self.assertEqual(observation["issues"], ["generator:invalid-program"])
        invoke.assert_not_called()

    def test_unexpected_identical_oracle_runtime_errors_do_not_pass(self):
        rows = observations()
        for backend in rows:
            for route in rows[backend]:
                rows[backend][route].update(status=1, stderr_base64=semantics.encoded(b"unexpected failure"))
        def invoke(_, backend, route, *args):
            return rows[backend][route]
        admission = subprocess.CompletedProcess([], 0, b"", b"")
        with patch.object(semantics.subprocess, "run", return_value=admission), patch.object(semantics, "invoke", side_effect=invoke):
            observation = semantics.evaluate(Path("/binary"), next(semantics.corpus(1, 1, 0)), 0, None, 1)
        self.assertEqual(observation["status"], "unqualified")
        self.assertIn("oracle:unexpected-result", observation["issues"])

    def test_generate_only_writes_replayable_sources_without_release_approval(self):
        with TemporaryDirectory() as temp, redirect_stdout(io.StringIO()):
            out = Path(temp) / "evidence"
            result = semantics.main(["--out", str(out), "--generate-only", "--cases", "8"])
            summary = json.loads((out / "summary.json").read_text())
            self.assertEqual(result, 0)
            self.assertEqual(len(list((out / "corpus").glob("*.flx"))), 8)
            self.assertEqual(summary["status"], "not-run")
            self.assertFalse(summary["release_qualification"])
            self.assertTrue(summary["unqualified_dimensions"])
            self.assertEqual(len(summary["checkout_before"]["revision"]), 40)
            with patch("sys.stderr", new=io.StringIO()), self.assertRaises(SystemExit):
                semantics.main(["--out", str(out), "--generate-only"])

    def test_failure_writes_minimized_reproducer_and_raw_receipt(self):
        binary = Path("/bin/true")
        failing = {"status": "fail", "issues": ["cli:ownership"], "observations": observations()}
        with TemporaryDirectory() as temp, redirect_stdout(io.StringIO()), patch.object(semantics, "evaluate", return_value=failing), patch.object(semantics, "checkout_identity", return_value={"revision": "a" * 40}):
            out = Path(temp) / "evidence"
            result = semantics.main(["--binary", str(binary), "--out", str(out), "--cases", "1", "--work-cutoffs", "--shrink-steps", "2"])
            summary = json.loads((out / "summary.json").read_text())
            self.assertEqual(result, 1)
            self.assertEqual(summary["status"], "fail")
            receipts = list((out / "failures").glob("*.json"))
            self.assertEqual(len(receipts), 2)
            receipt = json.loads(receipts[0].read_text())
            self.assertEqual(receipt["original"]["issues"], receipt["minimized"]["issues"])
            self.assertLessEqual(receipt["shrink_attempts"], 2)
            self.assertTrue(receipt["reproduction_confirmed"])
            self.assertTrue(receipts[0].with_suffix(".flx").is_file())

    def test_unstable_counterexample_does_not_claim_reproducibility(self):
        failing = {"status": "fail", "issues": ["cli:ownership"]}
        passing = {"status": "pass", "issues": []}
        with TemporaryDirectory() as temp, redirect_stdout(io.StringIO()), patch.object(semantics, "evaluate", side_effect=[failing, passing, failing, passing]), patch.object(semantics, "checkout_identity", return_value={"revision": "a" * 40}):
            out = Path(temp) / "evidence"
            result = semantics.main(["--binary", "/bin/true", "--out", str(out), "--cases", "1", "--work-cutoffs", "--shrink-steps", "0"])
            self.assertEqual(result, 1)
            summary = json.loads((out / "summary.json").read_text())
            self.assertEqual(summary["status"], "unqualified")
            self.assertTrue(all(row["reproduction_confirmed"] is False for row in summary["rows"]))

    def test_changes_and_incomplete_runs_are_unqualified(self):
        passing = {"status": "pass", "issues": [], "observations": observations()}
        with TemporaryDirectory() as temp, redirect_stdout(io.StringIO()), patch.object(semantics, "evaluate", return_value=passing), patch.object(semantics, "checkout_identity", side_effect=[{"revision": "a"}, {"revision": "b"}]):
            out = Path(temp) / "evidence"
            self.assertEqual(semantics.main(["--binary", "/bin/true", "--out", str(out), "--cases", "1", "--work-cutoffs"]), 1)
            summary = json.loads((out / "summary.json").read_text())
            self.assertEqual(summary["status"], "unqualified")
            self.assertTrue(summary["source_changed"])

    def test_invalid_parameters_fail_before_creating_evidence(self):
        with TemporaryDirectory() as temp:
            for invalid in (["--depth", "6"], ["--cases", "0"], ["--timeout", "nan"],
                            ["--work-cutoffs", "0"], ["--shrink-steps", "-1"]):
                with self.subTest(invalid=invalid), patch("sys.stderr", new=io.StringIO()), self.assertRaises(SystemExit):
                    semantics.main(["--generate-only", "--out", str(Path(temp) / "evidence"), *invalid])
            self.assertFalse((Path(temp) / "evidence").exists())

    def test_historical_binary_and_receipt_must_be_supplied_together(self):
        with TemporaryDirectory() as temp:
            for option in ("--historical-binary", "--historical-build-receipt"):
                with self.subTest(option=option), patch("sys.stderr", new=io.StringIO()), self.assertRaises(SystemExit):
                    semantics.main(["--generate-only", "--out", str(Path(temp) / "evidence"), option, "/bin/true"])


if __name__ == "__main__":
    unittest.main()
