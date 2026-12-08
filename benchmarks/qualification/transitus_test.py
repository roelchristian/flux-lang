"""Fast tests of the acceptance gate itself; run with python3 -B benchmarks/qualification/transitus_test.py."""

from pathlib import Path
from contextlib import redirect_stdout
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import json
import io
from itertools import product
import subprocess
import unittest
from unittest.mock import patch

from transitus import (
    MAX_AUDIT_BYTES, REFERENCE_BOUNDARY, REFERENCE_ENV, REFERENCE_MODE, REFERENCE_REFUSALS,
    PHASES, STRUCTURE_OUTPUT, Case, Witness, check_phases, compare, embedding_case,
    perf_report, read_audit, validate_reference_trace,
    CENSUS, CORPUS, ORACLE, invocation, main, packed_witness,
)
from harness.common import sha256


def valid():
    return {
        "schema": 2, "route": "cli", "backend": "vm", "image_entries": 1, "vm_instructions": 10,
        "hir_eval_entries": 0, "hir_fallback_entries": 0, "hir_root_action_entries": 0,
        "unsupported_entries": 0,
        "static_unsupported_entries": 0, "runtime_unsupported_entries": 0,
        REFERENCE_BOUNDARY: 0, REFERENCE_MODE: "strict", REFERENCE_REFUSALS: 0,
        "paths": {"scalar": 10, "native_kernel": 2},
    }


class GateTests(unittest.TestCase):
    def test_candidate_prefix_preserves_arguments_without_shell_wrappers(self):
        self.assertEqual(invocation(Path("/bin/flux"), ["check", "space name.flx"]),
                         [Path("/bin/flux"), "check", "space name.flx"])
        self.assertEqual(invocation([Path("/bin/flux"), "--backend", "vm"], ["repl"]),
                         [Path("/bin/flux"), "--backend", "vm", "repl"])

    def test_strict_collection_uses_requested_vm_without_requiring_prior_go(self):
        modes = (("--qualify-candidate", False), ("--qualify-candidate", True), ("--cutover", True))
        failures = (None, "candidate", "candidate_probe", "build", "runner", "hir-audit")
        for (flag, skip_perf), failure in product(modes, failures):
            default = flag == "--cutover"
            with self.subTest(flag=flag, skip_perf=skip_perf, failure=failure), TemporaryDirectory() as directory:
                root = Path(directory)
                bins = {name: root / name for name in
                        ("reference", "candidate", "reference_probe", "candidate_probe")}
                for name, path in bins.items():
                    path.write_text(name)
                receipt = root / "build.json"
                receipt.write_text(json.dumps({
                    "schema": 1, "reference_revision": ORACLE, "candidate_revision": "a" * 40,
                    "profile": "release", "rust_toolchain": "synthetic-test-only",
                    "binaries": {key: sha256(path) for key, path in bins.items()},
                    # Deliberately incomplete: collection must not demand an
                    # independent closure assertion before reproducing gaps.
                    "production_census": dict.fromkeys(CENSUS, "incomplete"),
                    "unsupported": ["synthetic open blocker"],
                }))
                argv = [str(bins["reference"]), str(bins["candidate"]),
                        "--reference-probe", str(bins["reference_probe"]),
                        "--candidate-probe", str(bins["candidate_probe"]),
                        "--receipt", str(receipt), flag]
                if skip_perf:
                    argv.extend(["--skip-perf", "--runs", "1"])
                output = io.StringIO()
                case = Case("closed-root", (str(CORPUS / "closed-root.flx"),), b"", status=42)
                runner_reads = 0

                def checksum(path):
                    nonlocal runner_reads
                    if failure == "runner" and Path(path).name == "transitus.py":
                        runner_reads += 1
                        if runner_reads > 1:
                            return "f" * 64
                    return sha256(path)

                def observe(*args, **kwargs):
                    if failure in ("candidate", "candidate_probe", "build"):
                        (receipt if failure == "build" else bins[failure]).write_text("changed during execution")
                    if failure == "hir-audit" and args[0].name == "closed-root":
                        raise ValueError("candidate execution was not VM-only")
                    return {}

                with patch.dict("os.environ", {"FLUX_BACKEND": "vm", "FLUX_REGISTRUM": "1"}), \
                        patch("transitus.corpus_cases", return_value=[case]), \
                        patch("transitus.workloads", return_value=[]), \
                        patch("transitus.sha256", side_effect=checksum), \
                        patch("transitus.run_cli", return_value=SimpleNamespace(stdout="synthetic version\n")), \
                        patch("transitus.resource_profile", return_value={}) as profile, \
                        patch("transitus.check_phases") as phases, \
                        patch("transitus.read_audit", return_value={}) as audit, \
                        patch("transitus.compare", side_effect=observe) as compared, \
                        patch("transitus.perf_report", return_value=[]) as perf, \
                        redirect_stdout(output):
                    self.assertEqual(main(argv), int(failure is not None))
                report = json.loads(output.getvalue())
                self.assertFalse(report["cutover_eligible"])
                self.assertEqual(report["verdict"], "NO-GO")
                self.assertEqual(report["performance_requested"], not skip_perf)
                cli = bins["candidate"] if default else [bins["candidate"], "--backend", "vm"]
                probe = (bins["candidate_probe"] if default
                         else [bins["candidate_probe"], "--candidate-vm"])
                if default:
                    self.assertEqual(report["mode"], "cutover-correctness")
                    self.assertEqual(report["default_correctness_passed"], failure is None)
                    self.assertNotIn("strict_candidate_evidence_passed", report)
                    self.assertIsNone(report["consummatio_receipt_sha256"])
                else:
                    self.assertEqual(report["mode"], "candidate-qualification")
                    self.assertEqual(report["strict_candidate_evidence_passed"], not skip_perf and failure is None)
                self.assertEqual(bool(report["blockers"]), failure is not None)
                if failure == "hir-audit":
                    self.assertIn("not VM-only", " ".join(report["blockers"]))
                elif failure is not None:
                    self.assertIn("changed during execution", " ".join(report["blockers"]))
                self.assertTrue(all(call.kwargs["strict"] for call in compared.call_args_list))
                for call in compared.call_args_list:
                    compared_case, _, candidate, _ = call.args
                    self.assertEqual(candidate, probe if compared_case.route == "embedding" else cli)
                self.assertTrue(all(call.kwargs["strict"] for call in audit.call_args_list))
                for calls in (profile.call_args_list, phases.call_args_list):
                    candidates = [call.args[1] for call in calls if call.args[0] == cli]
                    self.assertEqual({env["FLUX_OPTIMIZE"] for env in candidates}, {"0", "1"})
                    self.assertTrue(all("FLUX_BACKEND" not in env and "FLUX_REGISTRUM" not in env
                                        for env in candidates))
                    self.assertEqual(sum(env.get(REFERENCE_ENV) == "strict" for env in candidates), 2)
                if skip_perf:
                    perf.assert_not_called()
                    self.assertNotIn("performance", report)
                else:
                    self.assertEqual(perf.call_args.args[1], [bins["candidate"], "--backend", "vm"])
                    self.assertTrue(perf.call_args.kwargs["strict"])

    def test_candidate_collection_cannot_be_confused_with_cutover_or_preview(self):
        for mode in ("--cutover", "--registrum-preview", "--audit-preview"):
            with self.subTest(mode=mode), redirect_stdout(io.StringIO()), \
                    patch("sys.stderr", new_callable=io.StringIO), self.assertRaises(SystemExit) as error:
                main(["ref", "candidate", "--qualify-candidate", mode])
            self.assertEqual(error.exception.code, 2)

    def test_untimed_default_collection_still_requires_both_probes_and_build_identity(self):
        evidence = ["--reference-probe", "ref-probe", "--candidate-probe", "candidate-probe"]
        for flags in (evidence, ["--receipt", "build.json"]):
            with self.subTest(flags=flags), patch("sys.stderr", new_callable=io.StringIO) as error, \
                    self.assertRaises(SystemExit) as status:
                main(["ref", "candidate", "--cutover", "--skip-perf", *flags])
            self.assertEqual(status.exception.code, 2)
            self.assertIn("cutover needs a receipt, both probes", error.getvalue())

    def test_phases_checks_output_and_metric_shape_without_using_timings(self):
        good = b"".join(name.encode("ascii") + b"\t0\n" for name in PHASES)
        with patch("transitus.process", return_value=SimpleNamespace(
                returncode=0, stdout=STRUCTURE_OUTPUT, stderr=good)):
            check_phases("candidate", {})
        for stdout, stderr in ((b"", good), (STRUCTURE_OUTPUT, b""),
                               (STRUCTURE_OUTPUT, good + b"eval_ns\t10\n"),
                               (STRUCTURE_OUTPUT, good + b"unexpected diagnostic\n")):
            with self.subTest(stdout=stdout, stderr=stderr), \
                    patch("transitus.process", return_value=SimpleNamespace(
                        returncode=0, stdout=stdout, stderr=stderr)), self.assertRaises(ValueError):
                check_phases("candidate", {})

    def check(self, rows, *, route="cli", required=("scalar",), strict=True, witnesses=()):
        raw = None if rows is None else b"".join(
            json.dumps(row).encode("ascii") + b"\n" for row in rows
        )
        return self.audit(raw, route=route, required=required, strict=strict, witnesses=witnesses)

    def audit(self, raw, *, route="cli", required=("scalar",), strict=True, witnesses=()):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "audit.jsonl"
            if raw is not None:
                path.write_bytes(raw)
            return read_audit(path, route, required, strict=strict, witnesses=witnesses)

    def test_positive_attribution(self):
        row = self.check([valid()])
        self.assertEqual(row["executions"], 1)
        self.assertEqual(row["paths"], {"scalar": 10, "native_kernel": 2})
        self.assertEqual(row["counts"][REFERENCE_BOUNDARY], 0)
        self.assertEqual(row["backends"], {"vm": 1})

    def test_missing_attribution_and_unexercised_paths(self):
        for rows in [None, [], [True], [{**valid(), "paths": {"scalar": 0}}]]:
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                self.check(rows)
        with self.assertRaises(ValueError):
            self.check([valid()], required=("native_callback",))

    def test_positive_vm_counts_do_not_excuse_evaluator_or_fallback(self):
        for name in ("hir_eval_entries", "hir_fallback_entries", "unsupported_entries", REFERENCE_BOUNDARY):
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.check([{**valid(), name: 1}])

    def test_root_action_driver_is_not_vm_execution(self):
        row = {**valid(), "backend": "mixed", "hir_root_action_entries": 1}
        self.assertEqual(self.check([row], strict=False)["counts"]["hir_root_action_entries"], 1)
        self.assertEqual(self.check([row], strict=False)["counts"]["hir_eval_entries"], 0)
        with self.assertRaises(ValueError):
            self.check([row])

    def test_runtime_decline_after_vm_prefix_is_reliable_failed_ownership(self):
        runtime = {**valid(), "unsupported_entries": 1, "runtime_unsupported_entries": 1}
        observed = self.check([runtime], strict=False)
        self.assertEqual(observed["counts"]["unsupported_entries"], 1)
        self.assertEqual(observed["counts"]["vm_instructions"], 10)
        with self.assertRaisesRegex(ValueError, "not VM-only"):
            self.check([runtime])
        static = {**runtime, "runtime_unsupported_entries": 0, "static_unsupported_entries": 1}
        with self.assertRaisesRegex(ValueError, "after all lowering declined"):
            self.check([static], strict=False)

    def test_missing_or_inconsistent_unsupported_breakdown_cannot_qualify(self):
        for mutation in (
            {"static_unsupported_entries": None}, {"runtime_unsupported_entries": None},
            {"static_unsupported_entries": True}, {"runtime_unsupported_entries": False},
            {"static_unsupported_entries": 2}, {"runtime_unsupported_entries": -1},
            {"runtime_unsupported_entries": 1}, {"unsupported_entries": 1},
            {"runtime_unsupported_entries": 1, "unsupported_entries": 1, "image_entries": 0,
             "vm_instructions": 0, "backend": "none", "paths": {"scalar": 0}},
            {"runtime_unsupported_entries": 1, "unsupported_entries": 1, "vm_instructions": 0},
        ):
            with self.subTest(mutation=mutation), self.assertRaisesRegex(ValueError, "unsupported breakdown"):
                self.check([{**valid(), **mutation}])
        legacy = valid()
        del legacy["static_unsupported_entries"]
        del legacy["runtime_unsupported_entries"]
        self.check([legacy], strict=False)
        with self.assertRaisesRegex(ValueError, "unsupported breakdown"):
            self.check([legacy])

    def test_every_execution_must_have_a_vm_image(self):
        good = {**valid(), "route": "repl"}
        bad = {**good, "vm_instructions": 0}
        contracts = Witness("first input", ("scalar",)), Witness("second input", ("scalar",))
        kwargs = dict(route="repl", required=(), witnesses=contracts)
        with self.assertRaisesRegex(ValueError, "per-execution"):
            self.check([good, good], route="repl")
        self.assertEqual(self.check([good, good], **kwargs)["executions"], 2)
        for rows in ([good], [good, good, good], [good, bad],
                     [good, {**good, "hir_fallback_entries": 1}]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                self.check(rows, **kwargs)

    def test_repl_witnesses_cannot_be_borrowed_from_another_input(self):
        contract = Witness("first input", ("direct_call",)), Witness("second input", ("direct_call",))
        a = {**valid(), "route": "repl", "paths": {"scalar": 10, "direct_call": 2}}
        b = {**valid(), "route": "repl"}
        with self.assertRaisesRegex(ValueError, "execution 2 .*direct_call"):
            self.check([a, b], route="repl", required=(), witnesses=contract)

    def test_embedding_witnesses_bind_to_each_host_scenario(self):
        case = embedding_case()
        kwargs = dict(route=case.route, required=case.paths, witnesses=case.witnesses)
        rows = [
            {**valid(), "route": case.route, "paths": {
                "scalar": 10, **dict.fromkeys(witness.positive, 1), **dict(witness.exact),
            }}
            for witness in case.witnesses
        ]
        observed = self.check(rows, **kwargs)
        self.assertEqual(observed["executions"], 5)
        self.assertEqual(observed["records"], rows)
        self.assertEqual(observed["witness_contracts"][1]["exact"], {"host_force": 0})
        for index, key, value, detail in (
            (0, "source_api", 0, "source API"),
            (1, "host_force", None, "unforced host suspension"),
            (1, "host_force", 1, "unforced host suspension"),
            (2, "authority_guard", 0, "denied grant"),
            (3, "admitted_api", 0, "ordered replay"),
            (4, "cancel", 0, "cancellation"),
        ):
            bad = [{**row, "paths": dict(row["paths"])} for row in rows]
            if value is None:
                del bad[index]["paths"][key]
            else:
                bad[index]["paths"][key] = value
            with self.subTest(index=index, key=key, value=value), self.assertRaisesRegex(ValueError, detail):
                self.check(bad, **kwargs)
        swapped = rows[:2] + [rows[3], rows[2]] + rows[4:]
        with self.assertRaisesRegex(ValueError, "denied grant"):
            self.check(swapped, **kwargs)

    def test_nonexecuting_probes_must_have_no_sidecar_at_all(self):
        self.assertEqual(self.audit(None, route=None, required=())["executions"], 0)
        for data in (b"", json.dumps(valid()).encode("ascii") + b"\n"):
            with self.assertRaisesRegex(ValueError, "non-executing"):
                self.audit(data, route=None, required=())

    def test_boundary_entry_without_hir_dispatch_is_not_vm_only(self):
        legacy = valid()
        for field in (REFERENCE_BOUNDARY, REFERENCE_MODE, REFERENCE_REFUSALS):
            del legacy[field]
        self.assertEqual(self.check([legacy], strict=False)["backends"], {"vm": 1})
        with self.assertRaisesRegex(ValueError, REFERENCE_BOUNDARY):
            self.check([legacy])
        for value in (True, -1, 1, "0"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                self.check([{**valid(), REFERENCE_BOUNDARY: value}])

    def test_strict_requires_active_mode_and_a_measured_zero_refusal(self):
        for name, values in ((REFERENCE_MODE, (None, "observe", False)),
                             (REFERENCE_REFUSALS, (None, "0", True, -1, 1))):
            for value in values:
                row = valid()
                if value is None:
                    del row[name]
                else:
                    row[name] = value
                with self.subTest(name=name, value=value), self.assertRaises(ValueError):
                    self.check([row])

    def test_only_strict_audited_child_enables_reference_refusal(self):
        for strict in (False, True):
            with self.subTest(strict=strict), TemporaryDirectory() as directory:
                proof = Path(directory) / "audit.jsonl"
                observations = []

                def fake_process(binary, args, env, stdin):
                    observations.append(env)
                    if "FLUX_BACKEND_AUDIT" in env:
                        record = valid()
                        if not strict:
                            for name in (REFERENCE_MODE, REFERENCE_REFUSALS, REFERENCE_BOUNDARY):
                                del record[name]
                        proof.write_text(json.dumps(record) + "\n")
                    return subprocess.CompletedProcess([], 0, b"", b"")

                with patch.dict("os.environ", {REFERENCE_ENV: "strict"}), \
                        patch("transitus.process", side_effect=fake_process):
                    compare(Case("closed", (), b""), "ref", "cand", 0, baseline={}, switches={},
                            proof=proof, strict=strict)
                self.assertEqual([env.get(REFERENCE_ENV) for env in observations],
                                 [None, None, "strict" if strict else None])

    def test_packed_witnesses_require_vm_startup_and_policy_specific_commits(self):
        for name, policy in product(("packed-expression", "fused-comparison"), (0, 1)):
            with self.subTest(name=name, policy=policy):
                witness = packed_witness(name, policy)
                expected_commit = int(name == "fused-comparison" and policy == 1)
                startup = {
                    "initializers_entered": 2, "initializers_returned": 2,
                    "initializers_published": 2, "numeric_calls": 5, "packed_range_forms": policy,
                    "ready_compare_attempted": expected_commit,
                    "ready_compare_committed": expected_commit, "ready_compare_replayed": 0,
                }
                row = valid()
                row["paths"]["dense_vm_native_dispatch"] = 1
                row["startup"] = startup
                audit = self.check([row], required=(), witnesses=(witness,))
                self.assertEqual(audit["witness_contracts"][0]["startup"], startup)
                for field, bad in (("ready_compare_committed", 1 - expected_commit),
                                   ("ready_compare_replayed", 1), ("numeric_calls", True)):
                    with self.assertRaisesRegex(ValueError, f"startup.{field}"):
                        forged = {**row, "startup": {**startup, field: bad}}
                        self.check([forged], required=(), witnesses=(witness,))
                without_startup = {key: value for key, value in row.items() if key != "startup"}
                with self.assertRaisesRegex(ValueError, "missing strict startup witness"):
                    self.check([without_startup], required=(), witnesses=(witness,))

    def test_packed_cli_and_phase_audits_are_strict_but_samples_are_not_instrumented(self):
        events = []

        def capture(route, binary, env):
            sidecar = env.get("FLUX_BACKEND_AUDIT")
            events.append((route, binary, env.get(REFERENCE_ENV), bool(sidecar)))
            if sidecar:
                record = {**valid(), "route": route}
                if env.get(REFERENCE_ENV) != "strict":
                    del record[REFERENCE_BOUNDARY]
                Path(sidecar).write_text(json.dumps(record) + "\n")

        def fake_process(binary, args, env):
            capture("cli", binary, env)
            return subprocess.CompletedProcess([], 0, b"", b"")

        def fake_measure(binary, path, env, *, vm=False):
            capture("phases", binary, env)
            return {"eval_ns": 1, "peak_rss_kib": 1}

        workload = SimpleNamespace(name="packed-check", source="test")
        with TemporaryDirectory() as directory, \
                patch("transitus.workloads", return_value=[workload]), \
                patch("transitus.PACKED", {"packed-check": ("native_kernel",)}), \
                patch("transitus.process", side_effect=fake_process), \
                patch("transitus.measure", side_effect=fake_measure):
            report = perf_report("ref", "cand", Path(directory), 2, {}, {}, strict=True)
            self.assertTrue(report[0]["threshold_met"])
        self.assertEqual([event for event in events if event[3]], [
            ("cli", "cand", "strict", True), ("phases", "cand", "strict", True),
        ])
        self.assertTrue(any(route == "phases" and not sidecar for route, _, _, sidecar in events))
        for _, _, mode, sidecar in events:
            if not sidecar:
                self.assertIsNone(mode)

    def test_rejects_ambiguous_incomplete_or_oversized_jsonl(self):
        raw = json.dumps(valid()).encode("ascii")
        for malformed in (
            raw, raw + b"\n\n",
            raw.replace(b'"backend": "vm"', b'"backend": "mixed", "backend": "vm"') + b"\n",
            raw.replace(b'"scalar": 10', b'"scalar": 0, "scalar": 10') + b"\n",
            raw[:-1] + b', "extra": NaN}\n',
            raw[:-1] + b', "extra": "\xff"}\n',
            b" " * MAX_AUDIT_BYTES + raw + b"\n",
        ):
            with self.subTest(prefix=malformed[:50]), self.assertRaises(ValueError):
                self.audit(malformed)

    def test_scalar_path_cannot_contradict_instruction_count(self):
        for paths in ({}, {"scalar": 1, "native_kernel": 2}, {"scalar": True}):
            for strict in (False, True):
                with self.assertRaisesRegex(ValueError, "scalar dispatch"):
                    self.check([{**valid(), "paths": paths}], strict=strict)

    def test_preview_reports_valid_mixed_observations_without_proof(self):
        row = {**valid(), "backend": "mixed", "hir_eval_entries": 2, "hir_fallback_entries": 1}
        summary = self.check([row], strict=False)
        self.assertEqual(summary["backends"], {"mixed": 1})
        self.assertEqual(summary["counts"]["hir_fallback_entries"], 1)
        with self.assertRaises(ValueError):
            self.check([row])
        with self.assertRaises(ValueError):
            self.check([{**row, "backend": "vm"}], strict=False)

    def test_reused_audit_is_refused_before_running_children(self):
        case = Case("will-not-run", (), b"")
        with TemporaryDirectory() as directory, patch("transitus.process") as child:
            proof = Path(directory) / "audit.jsonl"
            proof.write_bytes(b"stale")
            with self.assertRaisesRegex(ValueError, "stale backend audit"):
                compare(case, "unused", "unused", 0, baseline={}, switches={}, proof=proof)
            child.assert_not_called()

    def test_false_or_stale_attribution_is_rejected(self):
        for values in ({"route": "profile"}, {"schema": True}, {"image_entries": False},
                       {"vm_instructions": -1}, {"backend": "hir"}):
            with self.subTest(values=values), self.assertRaises(ValueError):
                self.check([{**valid(), **values}])


class ReferenceTraceTests(unittest.TestCase):
    def entry(self):
        return {"number": 1, "parent": None, "expr_id": 7, "syntax_id": 4, "start": 10, "end": 18,
                "family": "call", "operation": "+", "stage": "root_force",
                "phase": "callback_execution", "origin": "stream.unary", "continuation": "stream_cursor",
                "owner": "vm", "refused": True, "hir_dispatches": 0, "first_reference_reason": None,
                "delegate": None, "machine": {"function": 0, "pc": 4, "expr_id": 9,
                                               "instruction": "stream.collect",
                                               "continuation": "machine_root"}}

    def row(self):
        return {**valid(), REFERENCE_BOUNDARY: 1, REFERENCE_REFUSALS: 1,
                "reference_trace": {"version": 1, "limit": 1, "recorded": 1, "dropped": 0,
                                    "complete": True, "allocation_failed": False,
                                    "entries": [self.entry()]}}

    def test_complete_reference_trace_positive_and_legacy_compatibility(self):
        self.assertEqual(validate_reference_trace(self.row()), [self.entry()])
        with self.assertRaisesRegex(ValueError, "missing reference trace evidence"):
            validate_reference_trace(valid())

    def test_incomplete_prefix_can_be_reported_but_not_qualified(self):
        row = self.row()
        row[REFERENCE_BOUNDARY] = 2
        row["reference_trace"].update(complete=False, dropped=1)
        with self.assertRaisesRegex(ValueError, "1 entries omitted"):
            validate_reference_trace(row)
        self.assertEqual(validate_reference_trace(row, require_complete=False), [self.entry()])
        row["reference_trace"].update(allocation_failed=True, recorded=0, dropped=2, entries=[])
        with self.assertRaisesRegex(ValueError, "allocation failed"):
            validate_reference_trace(row)

    def test_forged_locations_ownership_and_counts_are_rejected(self):
        for name, value in (
            ("parent", 1), ("number", True), ("start", 19), ("expr_id", True),
            ("refused", False), ("owner", "hir"), ("machine", None), ("phase", "claimed"), ("hir_dispatches", 1),
            ("delegate", {"function": 2, "expr_id": 8, "origin": "named"}),
        ):
            row = self.row()
            row["reference_trace"]["entries"][0][name] = value
            with self.subTest(name=name), self.assertRaises(ValueError):
                validate_reference_trace(row)
        row = self.row()
        del row["reference_trace"]["entries"][0]["machine"]
        with self.assertRaisesRegex(ValueError, "machine"):
            validate_reference_trace(row)
        for key, value in [(REFERENCE_REFUSALS, 0), (REFERENCE_BOUNDARY, 2), ("hir_eval_entries", 1)]:
            row = self.row()
            row[key] = value
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "reconcile"):
                validate_reference_trace(row)


if __name__ == "__main__":
    unittest.main()
