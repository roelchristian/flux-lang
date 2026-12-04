"""Unit and mocked protocol checks for the B15 same-artifact timing harness."""

from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from common import sha256

from transitus import (
    Case, COUNTS, PHASES, REFERENCE_BOUNDARY, REFERENCE_ENV, REFERENCE_MODE, REFERENCE_REFUSALS,
    Witness,
)
from transitus_perf import (
    CASE_CLASSES, COMPOSED, CONTEXTUAL_TRAVERSAL, LATENCY_RULES, PHASE_DETAIL_ENV, corpus, evaluate_latency,
    identify_binary, latency_rule, main, ownership, parse_attribution, parse_phase, require_release,
    samples, series, witness, witness_summary,
)


def record(route, backend):
    row = dict.fromkeys(COUNTS, 0)
    if backend == "vm":
        row.update(image_entries=1, vm_instructions=11)
    else:
        row["hir_eval_entries"] = 7
    return {
        **row, "schema": 2, "route": route, "backend": backend,
        "paths": {"scalar": row["vm_instructions"]},
        REFERENCE_MODE: "strict" if backend == "vm" else "observe",
        REFERENCE_BOUNDARY: row["hir_eval_entries"], REFERENCE_REFUSALS: 0,
    }


def receipt(digest):
    return {
        "schema": "flux-ferrum-build-v1",
        "binary_sha256": digest,
        "revision": "a" * 40,
        "cargo_lock_sha256": "b" * 64,
        "rustc_vv": "rustc 1.85.0\nrelease: 1.85.0",
        "cargo_version": "cargo 1.85.0",
        "target": "aarch64-apple-darwin",
        "profile": "release",
        "locked": True,
        "clean": True,
        "rustflags": [],
        "cargo_features": ["backend-audit"],
    }


def phase_text():
    return b"".join(f"{name}\t10\n".encode("ascii") for name in PHASES)


def detail_text(backend):
    vm = b"executable_admission_ns\t2\n" if backend == "vm" else b""
    return phase_text() + b"runtime_phase_schema\t1\n" + vm + (
        b"runtime_startup_ns\t0\nroot_execution_ns\t4\n"
    )


class AttributionTests(unittest.TestCase):
    def test_phase_attribution_rejects_partial_mixed_and_malformed_fields(self):
        vm = detail_text("vm")
        hir = detail_text("hir")
        self.assertEqual(parse_attribution(hir, "hir")["runtime_startup_ns"], 0)
        self.assertEqual(parse_attribution(vm, "vm")["executable_admission_ns"], 2)
        for backend, bad in [
            ("hir", vm), ("vm", hir), ("vm", vm + b"root_execution_ns\t3\n"),
            ("vm", vm.replace(b"phase_schema\t1", b"phase_schema\t2")),
            ("vm", vm.replace(b"execution_ns\t4", b"execution_ns\t9")),
            ("vm", vm.replace(b"execution_ns\t4", b"execution_ns\t-4")),
        ]:
            with self.subTest(backend=backend, bad=bad), self.assertRaises(ValueError):
                parse_attribution(bad, backend)


    def test_binary_identity_never_executes_with_inherited_loaders_or_backend(self):
        with patch.dict(os.environ, {"LD_PRELOAD": "not-a-library",
                                    "DYLD_INSERT_LIBRARIES": "not-a-library",
                                    "FLUX_BACKEND": "preview"}):
            with patch("transitus_perf.subprocess.run", return_value=subprocess.CompletedProcess(
                    ("flux", "--version"), 0, b"flux test\n", b"")) as run:
                self.assertEqual(identify_binary(Path("flux"), 3), "flux test")
        self.assertEqual(run.call_args.kwargs["timeout"], 3)
        env = run.call_args.kwargs["env"]
        for key in ("LD_PRELOAD", "DYLD_INSERT_LIBRARIES", "FLUX_BACKEND"):
            self.assertNotIn(key, env)


    def test_missing_mixed_refused_and_unattributed_records_fail_closed(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "record.jsonl"
            with self.assertRaisesRegex(ValueError, "no regular"):
                ownership(path, "phases", "vm", Witness("probe"))
            valid = record("phases", "vm")
            path.write_text(json.dumps(valid) + "\n", encoding="ascii")
            self.assertEqual(ownership(path, "phases", "vm", Witness("probe", ("scalar",))), valid)
            observed = record("phases", "hir")
            path.write_text(json.dumps(observed) + "\n", encoding="ascii")
            self.assertEqual(ownership(path, "phases", "hir", Witness("probe")), observed)
            for backend, row in [
                ("vm", {**valid, "backend": "mixed", "hir_eval_entries": 1}),
                ("vm", {**valid, REFERENCE_BOUNDARY: 1, REFERENCE_REFUSALS: 1}),
                ("vm", {**valid, "unsupported_entries": 1}),
                ("vm", {key: val for key, val in valid.items() if key != REFERENCE_BOUNDARY}),
                ("hir", valid),
                ("hir", {**observed, REFERENCE_MODE: "strict"}),
                ("hir", {**observed, REFERENCE_REFUSALS: 1}),
                ("hir", {**observed, REFERENCE_BOUNDARY: 0}),
            ]:
                with self.subTest(backend=backend, row=row):
                    path.write_text(json.dumps(row) + "\n", encoding="ascii")
                    with self.assertRaises(ValueError):
                        ownership(path, "phases", backend, Witness("probe"))

    def test_cohort_contracts_only_use_current_audit_emitter_keys(self):
        root = Path(__file__).resolve().parent.parent
        audit = (root / "src" / "runtime" / "engine" / "audit.rs").read_text(encoding="utf-8")
        base = audit.split('"paths": {', 1)[1].split("},", 1)[0]
        extended = audit.split("for (path, count) in [", 1)[1].split("] {", 1)[0]
        keys = set(re.findall(r'"([a-z0-9_]+)"\s*:\s*metrics\.', base))
        keys.update(re.findall(r'"([a-z0-9_]+)",\s*metrics\.', extended))
        self.assertIn("ready_packed_committed", keys)
        self.assertIn("seeded_fold_published", keys)
        with TemporaryDirectory() as scratch:
            cases = list(corpus(Path(scratch)))
        for case in cases:
            for policy in (0, 1):
                contract = witness(case, policy)
                with self.subTest(case=case.name, policy=policy):
                    self.assertTrue(set(contract.positive) | set(dict(contract.exact)))
                    self.assertFalse((set(contract.positive) | set(dict(contract.exact))) - keys)
        named = {case.name: case for case in cases}
        self.assertTrue(witness_summary(witness(named["reconciliation"], 0))
                        ["unavailable_specialized_evidence"])
        self.assertEqual(dict(witness(named[COMPOSED], 0).exact)["ready_packed_committed"], 0)
        self.assertEqual(dict(witness(named[COMPOSED], 1).exact)["ready_packed_committed"], 1)

    def test_seeded_publications_attest_each_workload_without_legacy_returns(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            fixtures = {case.name: case for case in corpus(root)}
            proof = root / "strict.jsonl"
            for case, count in (("fold", 2), (COMPOSED, 1)):
                for policy in (0, 1):
                    with self.subTest(case=case, policy=policy):
                        contract = witness(fixtures[case], policy)
                        self.assertEqual(dict(contract.exact)["seeded_fold_published"], count)
                        self.assertNotIn("strict_fold_vm_returns", contract.positive)
                        self.assertTrue(witness_summary(contract)["unavailable_specialized_evidence"])
                        valid = record("phases", "vm")
                        valid["paths"].update(dict.fromkeys(contract.positive, 1))
                        valid["paths"].update(contract.exact)
                        valid["paths"].update(strict_fold_vm_returns=0, strict_fold_stage_resumes=0)

                        def encoded(row):
                            return (json.dumps(row) + "\n").encode("ascii")

                        proof.write_bytes(encoded(valid))
                        self.assertEqual(ownership(proof, "phases", "vm", contract), valid)
                        missing = {k: v for k, v in valid["paths"].items() if k != "seeded_fold_published"}
                        legacy_only = {**missing, "strict_fold_vm_returns": count, "strict_fold_stage_resumes": count}
                        for events in [missing, legacy_only,
                                       {**valid["paths"], "seeded_fold_published": count - 1},
                                       {**valid["paths"], "seeded_fold_published": count + 1}]:
                            proof.write_bytes(encoded({**valid, "paths": events}))
                            with self.assertRaisesRegex(ValueError, f"exactly {count} seeded_fold_published"):
                                ownership(proof, "phases", "vm", contract)
                        mixed = {**valid, "backend": "mixed", "hir_eval_entries": 1}
                        proof.write_bytes(encoded(mixed))
                        with self.assertRaisesRegex(ValueError, "not VM-only"):
                            ownership(proof, "phases", "vm", contract)
                        proof.write_bytes(encoded(valid)[:-1])
                        with self.assertRaisesRegex(ValueError, "incomplete"):
                            ownership(proof, "phases", "vm", contract)

    def test_contextual_traversal_exact_counts_and_strict_audit(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            case = next(case for case in corpus(root) if case.name == CONTEXTUAL_TRAVERSAL)
            self.assertEqual(Path(case.args[0]).name, "owned-contextual.flx")
            self.assertEqual(case.stdout, b"?1 []\n?1 [2 4]\n?0\nok []\nok [2 4]\nerr 44\n")
            self.assertEqual(case.status, 0)
            expected = {
                "sequence_traversal_owned": 6, "traversal_published": 6,
                "traversal_callback_entered": 8, "traversal_callback_returned": 8,
                "host_leaf_returned": 6,
            }
            proof = root / "contextual.jsonl"
            for policy in (0, 1):
                with self.subTest(policy=policy):
                    contract = witness(case, policy)
                    self.assertEqual(dict(contract.exact), expected)
                    good = record("cli", "vm")
                    good["paths"].update(expected)
                    proof.write_text(json.dumps(good) + "\n", encoding="ascii")
                    self.assertEqual(ownership(proof, "cli", "vm", contract), good)
                    for key, count in expected.items():
                        for value in (None, count - 1, count + 1):
                            paths = good["paths"].copy()
                            if value is None:
                                del paths[key]
                            else:
                                paths[key] = value
                            proof.write_text(json.dumps({**good, "paths": paths}) + "\n", encoding="ascii")
                            with self.assertRaisesRegex(ValueError, f"exactly {count} {key}"):
                                ownership(proof, "cli", "vm", contract)
                    for invalid in (
                        {**good, "backend": "mixed", "hir_eval_entries": 1},
                        {**good, REFERENCE_BOUNDARY: 1, REFERENCE_REFUSALS: 1},
                    ):
                        proof.write_text(json.dumps(invalid) + "\n", encoding="ascii")
                        with self.assertRaises(ValueError):
                            ownership(proof, "cli", "vm", contract)
                    proof.write_text(json.dumps(good), encoding="ascii")
                    with self.assertRaisesRegex(ValueError, "incomplete"):
                        ownership(proof, "cli", "vm", contract)

    def test_absent_exact_zero_and_missing_positive_workload_counts_refuse(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "record.jsonl"
            row = record("phases", "vm")
            contract = Witness("ordered", ("stream_owned",), (("ready_packed_replayed", 0),))
            for reported in [
                {"scalar": 11},
                {"scalar": 11, "stream_owned": 1},
                {"scalar": 11, "stream_owned": 0, "ready_packed_replayed": 0},
                {"scalar": 11, "stream_owned": 1, "ready_packed_replayed": 1},
            ]:
                path.write_text(json.dumps({**row, "paths": reported}) + "\n", encoding="ascii")
                with self.assertRaises(ValueError):
                    ownership(path, "phases", "vm", contract)
            row["paths"].update(stream_owned=1, ready_packed_replayed=0)
            path.write_text(json.dumps(row) + "\n", encoding="ascii")
            self.assertEqual(ownership(path, "phases", "vm", contract), row)

    def test_only_existing_phase_keys_are_accepted(self):
        self.assertEqual(parse_phase(phase_text()), dict.fromkeys(PHASES, 10))
        for text in [
            phase_text() + b"eval_ns\t11\n",
            phase_text() + b"startup_ns\t1\n",
            phase_text().replace(b"eval_ns\t10\n", b""),
            phase_text().replace(b"eval_ns\t10\n", b"eval_ns\t0\n"),
        ]:
            with self.assertRaises(ValueError):
                parse_phase(text)

    def test_release_receipt_rejects_foreign_and_unqualified_artifacts(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "release.json"
            digest = "c" * 64
            valid = receipt(digest)
            path.write_text(json.dumps(valid), encoding="ascii")
            self.assertEqual(require_release(path, digest), valid)
            for overrides in (
                {"binary_sha256": "d" * 64},
                {"cargo_features": []},
                {"cargo_features": ["backend-audit", "backend-audit"]},
                {"profile": "debug"},
                {"locked": False},
                {"rustc_vv": "rustc 1.86.0\nrelease: 1.86.0"},
            ):
                path.write_text(json.dumps({**valid, **overrides}), encoding="ascii")
                with self.assertRaises(ValueError):
                    require_release(path, digest)


def timed_pairs(clock, durations):
    return [{"pair": i, "order": ["hir", "vm"] if i % 2 else ["vm", "hir"],
             "hir": {clock: h}, "vm": {clock: v}}
            for i, (h, v) in enumerate(durations, start=1)]


class LatencyTests(unittest.TestCase):
    def test_all_authored_cases_have_a_fixed_latency_class(self):
        with TemporaryDirectory() as scratch:
            cases = {case.name: latency_rule(case) for case in corpus(Path(scratch))}
        self.assertEqual(cases.keys(), CASE_CLASSES.keys())
        self.assertEqual({name for name, rule in cases.items() if rule["workload_class"] == "long"},
                         {"packed-expression", "fused-comparison", "packed-contraction", "deferred-order"})
        self.assertEqual(cases[COMPOSED]["route"], "cli")
        with self.assertRaisesRegex(ValueError, "no latency class declared"):
            latency_rule(Case("unknown", (), b""))

    def test_contextual_traversal_uses_the_existing_short_cli_rule(self):
        rule = latency_rule(Case(CONTEXTUAL_TRAVERSAL, (), b""))
        self.assertEqual(rule, {"workload_class": "short", **LATENCY_RULES["short"]})
        self.assertEqual((rule["route"], rule["clock"], rule["minimum_pairs"], rule["limit_ns"]),
                         ("cli", "cli_wall_ns", 30, 2_000_000))
        pairs = timed_pairs("cli_wall_ns", [(1, 2_000_001)] * 30)
        self.assertEqual(evaluate_latency(rule, pairs[:28], 28)["status"], "unqualified")
        self.assertEqual(evaluate_latency(rule, pairs, 30)["status"], "pass")
        pairs = timed_pairs("cli_wall_ns", [(1, 2_000_002)] * 30)
        self.assertEqual(evaluate_latency(rule, pairs, 30)["status"], "fail")

    def test_long_tail_regression_fails_despite_passing_median(self):
        rule = latency_rule(Case("packed-expression", (), b""))
        pairs = timed_pairs("eval_ns", [(100, 105)] * 94 + [(100, 135)] * 6)
        self.assertEqual(sorted(pair["vm"]["eval_ns"] / pair["hir"]["eval_ns"]
                                for pair in pairs)[49], 1.05)
        gate = evaluate_latency(rule, pairs, 100)
        self.assertEqual(gate["vm_hir_p95_ratio"], 1.35)
        self.assertEqual(gate["status"], "fail")
        for delta, want in [(119, "pass"), (120, "pass"), (121, "fail")]:
            checked = timed_pairs("eval_ns", [(100, 105)] * 94 + [(100, delta)] + [(100, 400)] * 5)
            self.assertEqual(evaluate_latency(rule, checked, 100)["status"], want)
        # The largest paired quotients need not align with either arm's tail.
        crossed = timed_pairs("eval_ns", [(100, 400)] * 5 + [(400, 100)] * 5 + [(100, 105)] * 90)
        self.assertEqual(evaluate_latency(rule, crossed, 100)["vm_hir_p95_ratio"], 1.05)

    def test_short_threshold_uses_signed_adjacent_deltas(self):
        rule = latency_rule(Case("closed-root", (), b""))
        for delta, want in [(2_000_000, "pass"), (2_000_001, "fail")]:
            # The VM wins five times by a large margin, but median paired
            # latency exceeds the threshold despite favorable marginal medians.
            samples = [(1, delta + 1)] * 14 + [(25_000_000, 25_000_000 + delta)] * 11
            samples += [(25_000_000, 1)] * 5
            gate = evaluate_latency(rule, timed_pairs("cli_wall_ns", samples), 30)
            self.assertEqual(gate["paired_median_vm_minus_hir_ns"], delta)
            self.assertEqual(gate["status"], want)
        faster = timed_pairs("cli_wall_ns", [(3_000_000, 100_000)] * 30)
        self.assertEqual(evaluate_latency(rule, faster, 30)["paired_median_vm_minus_hir_ns"], -2_900_000)
        half = timed_pairs("cli_wall_ns", [(1, 2_000_001)] * 15 + [(1, 2_000_002)] * 15)
        self.assertEqual(evaluate_latency(rule, half, 30)["status"], "fail")

    def test_missing_insufficient_and_invalid_clocks_are_unqualified(self):
        for name, kind in [("closed-root", "short"), ("fused-comparison", "long")]:
            rule = latency_rule(Case(name, (), b""))
            count = LATENCY_RULES[kind]["minimum_pairs"]
            clock = rule["clock"]
            pairs = timed_pairs(clock, [(1000, 1000)] * count)
            with self.subTest(name=name):
                self.assertIn("missing complete", evaluate_latency(rule, pairs[:-1], count)["reason"])
                self.assertIn("requires at least", evaluate_latency(rule, pairs[:-2], count - 2)["reason"])
                for bad in [0, -1, True, 1.0, None]:
                    pairs[-1]["vm"][clock] = bad
                    self.assertIn("positive integer", evaluate_latency(rule, pairs, count)["reason"])
                del pairs[-1]["vm"][clock]
                self.assertIn("missing timed clock", evaluate_latency(rule, pairs, count)["reason"])
                self.assertEqual(evaluate_latency(rule, pairs, count)["status"], "unqualified")


class SeriesTests(unittest.TestCase):
    def test_order_and_raw_data_are_preserved(self):
        order = []

        def make(backend):
            def run():
                order.append(backend)
                return {"eval_ns": len(order)}
            return run

        rows = samples(make("hir"), make("vm"), 4, 1, start_vm=True)
        self.assertEqual(order, ["vm", "hir", "vm", "hir", "hir", "vm", "vm", "hir", "hir", "vm"])
        self.assertEqual(rows[0], {
            "pair": 1, "order": ["vm", "hir"], "hir": {"eval_ns": 4}, "vm": {"eval_ns": 3},
        })
        self.assertEqual(rows[1]["order"], ["hir", "vm"])

    def fake_runner(self, *, altered_work=False, bad_detail=False, timing_error=None):
        calls = []

        def run(cmd, *, env, timeout, input, capture_output):
            self.assertEqual(cmd[:2], [Path("/pinned/flux"), "--backend"])
            self.assertEqual(input, b"authored input")
            self.assertTrue(capture_output)
            self.assertEqual(timeout, 30)
            backend = cmd[2]
            route = cmd[3] if cmd[3] in {"phases", "profile"} else "cli"
            source = cmd[3:] if route == "cli" else cmd[4:]
            self.assertEqual(len(source), 1)
            self.assertEqual(Path(source[0]).name, "case.flx")
            sidecar = env.get("FLUX_BACKEND_AUDIT")
            detailed = env.get(PHASE_DETAIL_ENV) == "1"
            calls.append((backend, "detail" if detailed else route, bool(sidecar), env["FLUX_OPTIMIZE"]))
            if detailed:
                self.assertEqual(route, "phases")
                self.assertIsNone(sidecar)
            if sidecar:
                self.assertEqual(env[REFERENCE_ENV], "strict" if backend == "vm" else "observe")
                Path(sidecar).write_text(json.dumps(record(route, backend)) + "\n", encoding="ascii")
            else:
                self.assertNotIn(REFERENCE_ENV, env)
                if not detailed and len(calls) == 12 and timing_error is not None:
                    raise timing_error
            stderr = b""
            if route == "phases":
                if detailed and not (bad_detail and backend == "vm"):
                    stderr = detail_text(backend)
                else:
                    stderr = phase_text()
            elif route == "profile":
                work = 12 if not altered_work or backend == "hir" else 13
                stderr = (
                    f"Resource profile\nwork_units\t{work}\ntracked_peak_bytes\t80\n"
                    "input_bytes\t0\noutput_bytes\t3\n"
                ).encode("ascii")
            return subprocess.CompletedProcess(cmd, 0 if route == "phases" else 7, b"ok\n", stderr)

        return calls, run

    def one_series(self, altered=False, detailed=False, bad_detail=False, *, short=False,
                   timing_error=None, count=2, check_only=False):
        calls, run = self.fake_runner(altered_work=altered, bad_detail=bad_detail, timing_error=timing_error)
        with TemporaryDirectory() as directory:
            root = Path(directory)
            file = root / "case.flx"
            file.write_bytes(b"! =>\n    7n\n")
            proof = root / "proof"
            proof.mkdir()
            case = Case("closed-root" if short else "packed-expression", (str(file),),
                        b"ok\n", stdin=b"authored input", status=7)
            with patch("transitus_perf.subprocess.run", side_effect=run):
                if altered:
                    with self.assertRaisesRegex(ValueError, "logical work"):
                        series(Path("/pinned/flux"), case, 1, proof, count, 1, 30, check_only)
                    return None, calls
                result = series(Path("/pinned/flux"), case, 1, proof, count, 1, 30, check_only,
                                phase_detail=detailed)
                return result, calls

    def test_all_ownership_and_resource_probes_are_separate_from_samples(self):
        result, calls = self.one_series()
        self.assertEqual(len(result["timing"]["pairs"]), 2)
        self.assertEqual(set(result["audits"]), {"hir", "vm"})
        self.assertEqual([row[0] for row in calls[6:]], ["vm", "hir", "vm", "hir", "hir", "vm"])
        self.assertTrue(all(row[2] for row in calls[:6]))
        self.assertTrue(all(row[1:] == ("phases", False, "1") for row in calls[6:]))
        self.assertEqual(result["resource_profiles"]["vm"]["tracked_peak_bytes"], 80)

    def test_short_clocks_are_for_the_ordinary_cli_script_only(self):
        result, calls = self.one_series(short=True)
        self.assertEqual(result["timing"]["route"], "cli")
        self.assertTrue(all(row[1:] == ("cli", False, "1") for row in calls[6:]))
        self.assertEqual(set(result["timing"]["pairs"][0]["hir"]), {"cli_wall_ns"})
        self.assertEqual(result["latency_gate"]["status"], "unqualified")
        self.assertEqual(result["latency_gate"]["minimum_pairs"], 30)
        self.assertEqual(result["latency_gate"]["observed_pairs"], 2)

    def test_script_arguments_are_rejected_before_any_observation(self):
        case = Case("closed-root", ("case.flx", "--", "script-arg"), b"")
        with patch("transitus_perf.subprocess.run") as run:
            with self.assertRaisesRegex(ValueError, "one file and no script arguments"):
                series(Path("/pinned/flux"), case, 0, Path("proof"), 30, 1, 30, False)
        run.assert_not_called()

    def test_timed_failures_retain_complete_pairs_and_completed_arm(self):
        for error in [subprocess.TimeoutExpired("flux", 30), KeyboardInterrupt()]:
            with self.subTest(error=type(error).__name__):
                result, calls = self.one_series(short=True, detailed=True, timing_error=error)
                timing = result["timing"]
                self.assertEqual(timing["status"], "incomplete")
                self.assertEqual(len(timing["pairs"]), 1)
                self.assertEqual(timing["partial_pair"]["pair"], 2)
                self.assertEqual(set(timing["partial_pair"]), {"pair", "order", "hir"})
                self.assertEqual(result["latency_gate"]["status"], "unqualified")
                self.assertEqual(result["latency_gate"]["observed_pairs"], 1)
                self.assertEqual(bool(result.get("cancelled")), isinstance(error, KeyboardInterrupt))
                self.assertEqual(any(call[1] == "detail" for call in calls), not result.get("cancelled", False))

    def test_audit_only_never_attests_a_latency_gate(self):
        result, calls = self.one_series(check_only=True)
        self.assertEqual(len(calls), 6)
        self.assertEqual(result["latency_gate"]["status"], "unqualified")
        self.assertEqual(result["latency_gate"]["reason"], "timing not requested")
        self.assertNotIn("timing", result)

    def test_detail_runs_once_per_backend_after_the_uninstrumented_pairs(self):
        result, calls = self.one_series(detailed=True)
        self.assertTrue(all(row[1] != "detail" for row in calls[:-2]))
        self.assertEqual(calls[-2:], [("hir", "detail", False, "1"), ("vm", "detail", False, "1")])
        self.assertNotIn("executable_admission_ns", result["profile_attribution"]["hir"])
        self.assertEqual(result["profile_attribution"]["vm"]["executable_admission_ns"], 2)
        self.assertTrue(all("root_execution_ns" not in pair["vm"] for pair in result["timing"]["pairs"]))

    def test_failed_optional_attribution_retains_raw_pairs_and_other_backend(self):
        result, calls = self.one_series(detailed=True, bad_detail=True)
        self.assertEqual(len(result["timing"]["pairs"]), 2)
        self.assertEqual(result["profile_attribution_status"], "incomplete")
        self.assertEqual(set(result["profile_attribution"]), {"hir"})
        self.assertIn("missing runtime phase attribution", result["profile_attribution_errors"]["vm"])
        self.assertEqual(calls[-2:], [("hir", "detail", False, "1"), ("vm", "detail", False, "1")])

    def mock_report(self, rows, *options):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "flux"
            binary.write_bytes(b"test artifact")
            binary.chmod(0o755)
            build = root / "artifact.json"
            build.write_text(json.dumps(receipt(sha256(binary))), encoding="ascii")
            output = io.StringIO()
            case = Case("closed-root", ("case.flx",), b"")
            with redirect_stdout(output), patch("transitus_perf.corpus", return_value=iter([case])), \
                    patch("transitus_perf.CASE_CLASSES", {case.name: "short"}), \
                    patch("transitus_perf.identify_binary", return_value="Flux test"), \
                    patch("transitus_perf.series", side_effect=rows):
                rc = main([str(binary), "--build-receipt", str(build), *options])
            return rc, json.loads(output.getvalue())

    def test_failed_optional_attribution_fails_report_without_invalidation_of_raw_pairs(self):
        preserved = {"pair": 1, "hir": {"cli_wall_ns": 10}, "vm": {"cli_wall_ns": 9}}
        partial_row = {"case": "closed-root", "optimize": 0, "latency_gate": {"status": "pass"},
                       "profile_attribution_status": "incomplete", "timing": {"pairs": [preserved]}}
        complete_row = {"case": "closed-root", "optimize": 1, "latency_gate": {"status": "pass"},
                        "profile_attribution_status": "attributable"}
        rc, report = self.mock_report([partial_row, complete_row], "--phase-detail")
        self.assertEqual(rc, 1)
        self.assertEqual(report["status"], "incomplete")
        self.assertEqual(report["selected_latency_status"], "pass")
        self.assertEqual(report["rows"][0]["status"], "attributable")
        self.assertEqual(report["rows"][0]["timing"]["pairs"], [preserved])

    def test_contextual_work_gate_rejects_wrong_totals_even_when_both_arms_match(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            case = next(case for case in corpus(root) if case.name == CONTEXTUAL_TRAVERSAL)
            for optimize in (0, 1):
                for h, v, error in [(178, 178, None), (177, 177, "exactly 178"), (178, 177, "logical work")]:
                    with self.subTest(optimize=optimize, hir=h, vm=v):
                        calls = []

                        def probe(_binary, _case, backend, route, _env, _timeout, proof, _contract):
                            self.assertIsNotNone(proof)
                            calls.append((backend, route))
                            work = h if backend == "hir" else v
                            return {"work_units": work, "input_bytes": 0, "output_bytes": len(case.stdout)}, {}

                        with patch("transitus_perf.invoke", side_effect=probe):
                            if error:
                                with self.assertRaisesRegex(ValueError, error):
                                    series(Path("/pinned/flux"), case, optimize, root, 30, 0, 30, False)
                            else:
                                result = series(Path("/pinned/flux"), case, optimize, root, 30, 0, 30, True)
                                self.assertNotIn("timing", result)
                                self.assertEqual(result["resource_profiles"]["vm"]["work_units"], 178)
                        self.assertEqual(len(calls), 6)

    def test_semantic_budget_drift_never_gets_timed(self):
        _, calls = self.one_series(altered=True)
        self.assertEqual(len(calls), 6)
        self.assertTrue(all(row[2] for row in calls))

    def test_one_measured_policy_failure_exits_nonzero_even_if_other_passes(self):
        losing = {"case": "closed-root", "optimize": 0, "latency_gate": {"status": "fail"}}
        winning = {"case": "closed-root", "optimize": 1, "latency_gate": {"status": "pass"}}
        for rows in [[losing, winning], [winning, losing]]:
            rc, report = self.mock_report(rows)
            self.assertEqual(rc, 1)
            self.assertEqual(report["status"], "latency-threshold-exceeded")
            self.assertEqual(report["selected_latency_status"], "fail")
            self.assertFalse(report["cutover_authorized"])

    def test_a_known_regression_does_not_hide_missing_timing_in_another_policy(self):
        rc, report = self.mock_report([
            {"case": "closed-root", "optimize": 0, "latency_gate": {"status": "fail"}},
            {"case": "closed-root", "optimize": 1, "latency_gate": {"status": "unqualified"}},
        ])
        self.assertEqual(rc, 1)
        self.assertEqual(report["status"], "incomplete")
        self.assertEqual(report["selected_latency_status"], "fail")
        self.assertEqual(report["rows"][1]["latency_gate"]["status"], "unqualified")

    def test_incomplete_policy_gets_no_timing_and_makes_the_report_fail(self):
        rc, report = self.mock_report([{"case": "closed-root", "optimize": 0},
                                       ValueError("vm phases: no regular audit")], "--check-only")
        self.assertEqual(rc, 1)
        self.assertEqual(report["status"], "incomplete")
        self.assertEqual(report["selected_latency_status"], "unqualified")
        self.assertFalse(report["cutover_authorized"])
        self.assertEqual(report["rows"][1]["status"], "incomplete")
        self.assertNotIn("timing", report["rows"][1])

    def test_clean_audit_only_is_successful_but_timing_unqualified(self):
        rows = [{"case": "closed-root", "optimize": policy} for policy in (0, 1)]
        rc, report = self.mock_report(rows, "--check-only")
        self.assertEqual(rc, 0)
        self.assertEqual(report["status"], "attributable")
        self.assertEqual(report["selected_latency_status"], "unqualified")

    def test_interruption_keeps_unrun_policy_explicit(self):
        rc, report = self.mock_report([KeyboardInterrupt()])
        self.assertEqual(rc, 1)
        self.assertEqual(report["status"], "incomplete")
        self.assertEqual(report["selected_latency_status"], "unqualified")
        self.assertTrue(report["rows"][0]["cancelled"])
        self.assertEqual(report["unrun_series"], [{"case": "closed-root", "optimize": 1}])


if __name__ == "__main__":
    unittest.main()
