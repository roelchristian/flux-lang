"""Unit and mocked protocol checks for the B15 same-artifact timing harness."""

from contextlib import redirect_stdout
from copy import deepcopy
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from harness.common import sha256

from transitus import (
    BENCH, Case, COUNTS, PHASES, REFERENCE_BOUNDARY, REFERENCE_ENV, REFERENCE_MODE, REFERENCE_REFUSALS,
    Witness,
)
from transitus_perf import (
    CASE_CLASSES, COMPOSED, CONTEXTUAL_TRAVERSAL, LATENCY_RULES, PHASE_DETAIL_ENV, corpus, evaluate_latency,
    COST_BOUNDARIES, HOST_CONTROLS, Performance, build_branch_provenance, capture_performance, collector_source,
    cost_decomposition, fixture_identity, identify_binary, latency_rule,
    main, merge_manifest_cases, ownership, parse_attribution,
    parse_phase, profile_attribution, require_release, samples, series, session_host_controls,
    startup_witness, validate_qualification_report, witness, witness_summary,
)
from transitus_capture import LINUX_RSS, aa_gate, linux_child_rss, median_ratio_gate, native_wait4, rss_provider
from harness.protocol import LIMITS


def record(route, backend):
    row = dict.fromkeys(COUNTS, 0)
    if backend == "vm":
        row.update(image_entries=1, vm_instructions=11)
    else:
        row["hir_eval_entries"] = 7
    return {
        **row, "schema": 2, "route": route, "backend": backend,
        "static_unsupported_entries": 0, "runtime_unsupported_entries": 0,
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


def detail_v2_text(backend):
    fields = {
        "runtime_phase_schema": 2, "frontend_prepare_ns": 45,
        "runtime_startup_ns": 2, "root_execution_ns": 4, "runtime_settlement_ns": 1,
        "runtime_other_ns": 1 if backend == "vm" else 3,
        "executable_lowering_ns": 1 if backend == "vm" else 0,
        "executable_verification_ns": 1 if backend == "vm" else 0,
        "executable_preparation_ns": 0, "executable_lowering_attempts": 1 if backend == "vm" else 0,
        "executable_verification_attempts": 1 if backend == "vm" else 0,
        "executable_cache_hits": 0, "executable_cache_misses": 1 if backend == "vm" else 0,
        "startup_render_ns": 1, "startup_host_io_ns": 1, "root_render_ns": 2, "root_host_io_ns": 1,
    }
    if backend == "vm":
        fields["executable_admission_ns"] = 2
    return phase_text() + b"".join(f"{key}\t{value}\n".encode("ascii") for key, value in fields.items())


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


    def test_v2_detail_validates_both_inclusive_partitions_without_waiving_legacy_phases(self):
        for backend in ("hir", "vm"):
            full = detail_v2_text(backend)
            parsed = parse_attribution(full, backend, 2)
            self.assertEqual(parsed["runtime_phase_schema"], 2)
            self.assertEqual(parsed["eval_ns"], 10)
            self.assertEqual(parsed["frontend_prepare_ns"], 45)
            for old in (detail_text(backend), full.replace(b"runtime_other_ns", b"absent_metric"),
                        full.replace(b"root_execution_ns\t4", b"root_execution_ns\t5"),
                        full.replace(b"frontend_prepare_ns\t45", b"frontend_prepare_ns\t39"),
                        full.replace(b"startup_render_ns\t1", b"startup_render_ns\t2"),
                        full.replace(b"executable_preparation_ns\t0", b"executable_preparation_ns\t1")):
                with self.subTest(backend=backend, data=old), self.assertRaises(ValueError):
                    parse_attribution(old, backend, 2)
        with self.assertRaisesRegex(ValueError, "cannot report executable activity"):
            parse_attribution(detail_v2_text("hir").replace(b"executable_cache_hits\t0",
                                                          b"executable_cache_hits\t1"), "hir", 2)

    def test_v2_keeps_authored_nonzero_status_while_v1_expects_compatibility_status(self):
        case = Case("closed-root", ("fixture.flx",), b"ok", status=42)
        for schema, status, content in ((1, 0, detail_text("hir")), (2, 42, detail_v2_text("hir"))):
            reply = subprocess.CompletedProcess([], status, b"ok", content)
            with patch("transitus_perf.subprocess.run", return_value=reply) as called:
                self.assertEqual(profile_attribution(Path("/flux"), case, "hir", {}, 3, schema)
                                 ["runtime_phase_schema"], schema)
                self.assertEqual(called.call_args.kwargs["env"][PHASE_DETAIL_ENV], str(schema))

    def test_fused_comparison_requires_real_startup_commit_and_single_producer(self):
        with TemporaryDirectory() as tmp:
            proof = Path(tmp) / "proof.jsonl"
            contract = Witness("fused-comparison", ("scalar",))
            for policy in (0, 1):
                expected = startup_witness(contract.name, policy)
                self.assertEqual(expected["initializers_published"], 2)
                row = record("phases", "vm")
                row["startup"] = expected.copy()
                proof.write_text(json.dumps(row) + "\n", encoding="ascii")
                self.assertEqual(ownership(proof, "phases", "vm", contract, startup=expected), row)
                for change in ({"ready_compare_committed": 1 - policy},
                               {"ready_compare_replayed": 1}, {"initializers_published": 3},
                               {"ready_compare_attempted": bool(policy)}):
                    row["startup"] = {**expected, **change}
                    proof.write_text(json.dumps(row) + "\n", encoding="ascii")
                    with self.assertRaisesRegex(ValueError, "exactly"):
                        ownership(proof, "phases", "vm", contract, startup=expected)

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
        root = Path(__file__).resolve().parents[2]
        audit = (root / "src" / "runtime" / "engine" / "audit.rs").read_text(encoding="utf-8")
        base = audit.split('"paths": {', 1)[1].split("},", 1)[0]
        keys = set(re.findall(r'"([a-z0-9_]+)"\s*:\s*metrics\.', base))
        for extended in re.findall(r"for \(path, count\) in \[(.*?)\] \{", audit, re.S):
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


    def test_named_fused_comparison_p95_pass_does_not_waive_222x_median(self):
        rule = latency_rule(Case("fused-comparison", (), b""))
        pairs = timed_pairs("eval_ns", [(100, 222)] * 90 + [(250, 222)] * 10)
        self.assertEqual(evaluate_latency(rule, pairs, 100)["status"], "pass")
        candidate = median_ratio_gate("eval_ns", pairs, 100)
        self.assertEqual(candidate["vm_hir_ratio_of_medians"], 2.22)
        self.assertEqual(candidate["status"], "fail")

    def test_median_of_quotients_cannot_disguise_a_ratio_of_medians_failure(self):
        pairs = timed_pairs("eval_ns", [(70, 55)] * 49 + [(100, 140)] * 2 + [(160, 120)] * 49)
        gate = median_ratio_gate("eval_ns", pairs, 100)
        self.assertEqual(gate["vm_hir_ratio_of_medians"], 1.2)
        self.assertLess(gate["descriptive_median_of_paired_vm_hir_quotients"], 1.10)
        self.assertEqual(gate["status"], "fail")
        pairs[1]["order"] = pairs[0]["order"]
        self.assertEqual(median_ratio_gate("eval_ns", pairs, 100)["status"], "unqualified")

    def test_physical_rss_gate_refuses_tracked_bytes_unavailable_or_missing_samples(self):
        key = "process_peak_rss_bytes"
        for vm, expected in [(109, "pass"), (110, "pass"), (111, "fail")]:
            self.assertEqual(median_ratio_gate(key, timed_pairs(key, [(100, vm)] * 100), 100)
                             ["status"], expected)
        self.assertEqual(median_ratio_gate(key, timed_pairs("tracked_peak_bytes", [(100, 104)] * 100), 100)
                         ["status"], "unqualified")
        self.assertEqual(median_ratio_gate(key, [], 100, reason="no platform provider")["status"], "unqualified")

    def test_hir_hir_noise_is_mirrored_and_never_confused_with_vm_measurements(self):
        def control(a, b):
            return samples(lambda: {"eval_ns": a}, lambda: {"eval_ns": b}, 100, 5, False,
                           arms=("a", "b"))
        self.assertEqual(aa_gate(control(100, 100), "eval_ns", 100)["status"], "pass")
        self.assertEqual(aa_gate(control(100, 109), "eval_ns", 100)["status"], "fail")
        self.assertEqual(aa_gate(control(100, 111), "eval_ns", 100)["status"], "fail")
        self.assertEqual(aa_gate(control(111, 100), "eval_ns", 100)["status"], "fail")
        self.assertEqual(aa_gate(control(100, 100)[:-1], "eval_ns", 100)["status"], "unqualified")

    @unittest.skipUnless(rss_provider(), "requires Linux per-child RSS provider")
    def test_live_wait4_reports_the_specific_child_not_a_previous_high_water(self):
        def child(source):
            proc, rss = linux_child_rss([sys.executable, "-c", source],
                                        env=os.environ.copy(), timeout=5, input=b"seed")
            self.assertEqual((proc.returncode, proc.stdout, proc.stderr), (0, b"seed", b""))
            return rss
        plain = "import sys; sys.stdout.buffer.write(sys.stdin.buffer.read())"
        high = child("x=bytearray(24*1024*1024); x[::4096]=b'x'*6144; " + plain)
        low = child(plain)
        self.assertGreater(high - low, 8 * 1024 * 1024)
        self.assertEqual(low % 1024, 0)
        # Linux can charge those resident Python pages to a child spawned
        # directly by this process. A fresh native trampoline must isolate
        # the measured child's high-water mark from the collector's growth.
        ballast = bytearray(32 * 1024 * 1024)
        ballast[::4096] = b"x" * (len(ballast) // 4096)
        grown_parent_child = child(plain)
        self.assertLess(grown_parent_child, low + 8 * 1024 * 1024)
        with self.assertRaises(subprocess.TimeoutExpired):
            linux_child_rss([sys.executable, "-c", "import time; time.sleep(30)"],
                            env=os.environ.copy(), timeout=.025, input=b"")

    def test_wait4_timeout_reaps_boundedly_without_waiting_for_escaped_pipe_eof(self):
        process = Mock(pid=42, stdin=Mock(), stdout=Mock(), stderr=Mock())
        process.communicate.side_effect = subprocess.TimeoutExpired("flux", .025)
        with patch("transitus_capture.subprocess.Popen", return_value=process), \
                patch("transitus_capture.os.killpg") as kill:
            with self.assertRaises(subprocess.TimeoutExpired):
                native_wait4("/wait4", ["/flux"], env={}, timeout=.025, input=b"")
        self.assertEqual(process.communicate.call_count, 1)
        process.wait.assert_called_once_with(timeout=1)
        self.assertEqual(kill.call_args.args[0], 42)
        for pipe in (process.stdin, process.stdout, process.stderr):
            pipe.close.assert_called_once_with()

    def test_two_session_capture_keeps_aa_rss_and_opt_in_phase_series_separate(self):
        case = Case("closed-root", ("fixture.flx",), b"")
        rule = latency_rule(case)
        binary = Path("/flux")
        route_calls = []
        def invoke_sample(_binary, _case, backend, route, *_rest):
            route_calls.append((backend, route))
            return {"cli_wall_ns": 100} if route == "cli" else {"eval_ns": 100}
        def detail(_binary, _case, backend, _env, _timeout, schema):
            route_calls.append((backend, f"v{schema}"))
            return parse_attribution(detail_v2_text(backend), backend, schema)
        with patch("transitus_perf.invoke", side_effect=invoke_sample), \
                patch("transitus_perf.rss_observation", return_value={"process_peak_rss_bytes": 1024,
                                                                       "rss_above_launch_floor": True}), \
                patch("transitus_perf.rss_provider", return_value={"method": "mock-provider"}), \
                patch("transitus_perf.profile_attribution", side_effect=detail):
            got = capture_performance(binary, case, 1, 100, 5, 3, {}, rule, Performance(2, True))
        self.assertEqual([row["index"] for row in got], [1, 2])
        self.assertEqual(got[0]["series"]["latency"]["pairs"][0]["order"], ["vm", "hir"])
        self.assertEqual(got[1]["series"]["latency"]["pairs"][0]["order"], ["hir", "vm"])
        self.assertEqual(got[0]["series"]["aa_execution"]["pairs"][0]["order"], ["b", "a"])
        for row in got:
            self.assertEqual(set(row["series"]), {"latency", "execution", "rss", "aa_execution",
                                                  "aa_short_cli", "phase_detail_v2"})
            self.assertTrue(all(gate["status"] == "pass" for gate in row["gates"].values()))
            self.assertNotIn("process_peak_rss_bytes", row["series"]["execution"]["pairs"][0]["vm"])
            self.assertNotIn("runtime_phase_schema", row["series"]["execution"]["pairs"][0]["vm"])
            self.assertEqual(row["series"]["phase_detail_v2"]["distribution"]["vm"]["runtime_startup_ns"],
                             {"median": 2, "p95_nearest_rank": 2})
        self.assertIn(("hir", "v2"), route_calls)
        self.assertIn(("vm", "v2"), route_calls)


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

    @unittest.skipUnless((BENCH / "qualification" / "transitus_c" / "manifest.json").is_file(),
                         "requires the integrated T.C.01 fixture manifest")
    def test_integrated_manifest_uses_authored_fixture_hashes_and_enforces_overlap(self):
        path = BENCH / "qualification" / "transitus_c" / "manifest.json"
        declared = json.loads(path.read_bytes())
        with TemporaryDirectory() as directory:
            scratch = Path(directory)
            original = {case.name: case for case in corpus(scratch)}
            merged, manifest = merge_manifest_cases(scratch, original)
            self.assertEqual(manifest["sha256"], sha256(path))
            self.assertEqual(manifest["prerequisite_revision"], declared["prerequisite_revision"])
            for fixture in declared["fixtures"]:
                case = merged[fixture["name"]]
                self.assertEqual(sha256(Path(case.args[0])), fixture["source_sha256"], case.name)
            # A valid manifest cannot override a differently authored workload.
            authored = Path(original["fused-comparison"].args[0])
            authored.write_bytes(authored.read_bytes() + b"\n")
            with self.assertRaisesRegex(ValueError, "disagrees with authored workload fused-comparison"):
                merge_manifest_cases(scratch, original)

    def mock_report(self, rows, *options, fixture_manifest=None):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "flux"
            binary.write_bytes(b"test artifact")
            binary.chmod(0o755)
            build = root / "artifact.json"
            build.write_text(json.dumps(receipt(sha256(binary))), encoding="ascii")
            output = io.StringIO()
            fixture = root / "case.flx"
            fixture.write_text("!^ =>\n    ()\n", encoding="ascii")
            case = Case("closed-root", (str(fixture),), b"")
            with redirect_stdout(output), patch("transitus_perf.corpus", return_value=iter([case])), \
                    patch("transitus_perf.CASE_CLASSES", {case.name: "short"}), \
                    patch("transitus_perf.identify_binary", return_value="Flux test"), \
                    patch("transitus_perf.merge_manifest_cases",
                          side_effect=lambda _scratch, cases: (cases, fixture_manifest)), \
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

    def qualified_mock(self, rows, *, prereq_status="verified-ancestor", manifest_baseline="d" * 40,
                       reported_branch=None, detail=True):
        identity = {"revision": "a" * 40, "tree": "c" * 40, "prerequisite": "d" * 40,
                    "branch": "actual-head", "prerequisite_relationship": prereq_status,
                    "tracked_source_clean": True, "cargo_lock_sha256": "b" * 64}
        manifest = {"path": "Cargo.lock", "sha256": sha256(Path(__file__).resolve().parents[2] / "Cargo.lock"),
                    "programme_item": "T.C.01", "prerequisite_revision": manifest_baseline}
        build = receipt("f" * 64)
        if reported_branch is not None:
            build["branch"] = reported_branch
        with patch("transitus_perf.collector_source", return_value=identity), \
                patch("transitus_perf.require_release", return_value=build), \
                patch("transitus_perf.cpu_affinity"), \
                patch("transitus_perf.host_snapshot", return_value={"runner_allowed_cpus": [0]}):
            return self.mock_report(rows, "--controlled-host", "--cpu", "0",
                                    *(("--phase-detail-v2",) if detail else ()), fixture_manifest=manifest)

    @staticmethod
    def qualified_rows():
        gate = {"status": "pass", "complete": True}
        base = {key: gate for key in ("latency_gate", "execution_median_gate", "process_rss_gate",
                                      "aa_execution_gate", "aa_short_cli_gate", "host_controls_gate")}
        return [{**base, "case": "closed-root", "optimize": policy,
                 "sessions": [{"series": {"phase_detail_v2": {"status": "complete"}}} for _ in range(2)]}
                for policy in (0, 1)]

    def test_one_measured_policy_failure_exits_nonzero_even_if_other_passes(self):
        losing, winning = self.qualified_rows()
        losing["latency_gate"] = {"status": "fail", "complete": True}
        for rows in [[losing, winning], [winning, losing]]:
            rc, report = self.qualified_mock(rows)
            self.assertEqual(rc, 1)
            self.assertEqual(report["status"], "latency-threshold-exceeded")
            self.assertEqual(report["qualification"]["status"], "red")
            self.assertEqual(report["selected_latency_status"], "fail")
            self.assertFalse(report["cutover_authorized"])

    def test_qualification_requires_actual_v2_phases_and_reports_availability(self):
        rows = self.qualified_rows()
        rc, report = self.qualified_mock(rows)
        self.assertEqual(rc, 0)
        self.assertEqual(report["paired_phase_detail_status"], "complete")
        self.assertNotIn("executable_lowering_verification_ns", report["unavailable"])
        self.assertNotIn("render_ns", report["unavailable"])
        self.assertIn("steady_state_execution_ns", report["unavailable"])
        rc, report = self.qualified_mock(rows, detail=False)
        self.assertEqual(rc, 1)
        self.assertEqual(report["paired_phase_detail_status"], "not-requested")
        self.assertIn("requires paired schema-2", " ".join(report["qualification"]["blockers"]))
        rows[-1]["sessions"].pop()
        rc, report = self.qualified_mock(rows)
        self.assertEqual(rc, 1)
        self.assertEqual(report["paired_phase_detail_status"], "incomplete")
        self.assertIn("incomplete", report["unavailable"]["render_ns"])

    def test_unrelated_prerequisite_manifest_drift_and_declared_branch_mismatch_block_receipt(self):
        rows = self.qualified_rows()
        for change, error in [
                ({"prereq_status": "not-an-ancestor"}, "not a verified earlier Git ancestor"),
                ({"manifest_baseline": "f" * 40}, "does not match the T.C.01 fixture manifest"),
                ({"reported_branch": "unrelated"}, "does not agree with verified checkout branch")]:
            with self.subTest(change=change):
                rc, report = self.qualified_mock(rows, **change)
                self.assertEqual(rc, 1)
                self.assertEqual(report["qualification"]["status"], "incomplete")
                self.assertIn(error, " ".join(report["qualification"]["blockers"]))
        rc, report = self.qualified_mock(rows, reported_branch="actual-head")
        self.assertEqual(rc, 0)
        self.assertEqual(report["build_branch"],
                         {"declared": "actual-head", "verified": "actual-head", "relationship": "matches"})
        self.assertEqual(build_branch_provenance({"branch": "detached"}, {"branch": "main"})["relationship"],
                         "unverified")

    def test_source_prerequisite_verifies_actual_git_ancestry(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            def git(*args):
                cmd = ["git", "-c", "user.email=test@example.com", "-c", "user.name=Test", *args]
                return subprocess.check_output(cmd, cwd=root, stderr=subprocess.PIPE, text=True).strip()
            git("init", "-q")
            git("commit", "-qm", "base", "--allow-empty")
            oldest = git("rev-parse", "HEAD")
            git("commit", "-qm", "parent", "--allow-empty")
            parent = git("rev-parse", "HEAD")
            git("commit", "-qm", "candidate", "--allow-empty")
            head = git("rev-parse", "HEAD")
            unrelated = git("commit-tree", "HEAD^{tree}", "-m", "unrelated")
            self.assertEqual(collector_source(root, None)["prerequisite_relationship"], "first-parent")
            inherited = collector_source(root, None, oldest)
            self.assertEqual(inherited["prerequisite"], oldest)
            self.assertEqual(inherited["prerequisite_origin"], "C.01 fixture manifest")
            self.assertEqual(inherited["prerequisite_relationship"], "verified-ancestor")
            self.assertEqual(collector_source(root, parent, oldest)["prerequisite_origin"], "explicit")
            self.assertEqual(collector_source(root, unrelated)["prerequisite_relationship"], "not-an-ancestor")
            for malformed_or_unknown in (head, "a" * 40, git("rev-parse", "HEAD^{tree}")):
                self.assertIsNone(collector_source(root, malformed_or_unknown)["prerequisite_relationship"])

    def test_a_known_regression_does_not_hide_missing_timing_in_another_policy(self):
        rc, report = self.mock_report([
            {"case": "closed-root", "optimize": 0, "latency_gate": {"status": "fail"}},
            {"case": "closed-root", "optimize": 1, "latency_gate": {"status": "unqualified"}},
        ])
        self.assertEqual(rc, 1)
        self.assertEqual(report["status"], "incomplete")
        self.assertEqual(report["selected_latency_status"], "fail")
        self.assertEqual(report["rows"][1]["latency_gate"]["status"], "unqualified")
        retained = report["rows"][1]["reproduction"]
        self.assertEqual(retained["source_utf8"], "!^ =>\n    ()\n")
        self.assertEqual(retained["optimization_policy"], 1)
        self.assertEqual(retained["limits"], LIMITS)
        self.assertEqual(retained["reference_audit_modes"], {"hir": "observe", "vm": "strict"})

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


class ArchivedQualificationTests(unittest.TestCase):
    """Synthetic observations exercise validation, never stand in for a receipt."""

    @staticmethod
    def passing_report():
        baseline = dict.fromkeys(HOST_CONTROLS)
        baseline.update(platform="Linux", architecture="x86_64", cpu_model="test CPU", logical_cpu_count=2,
                        requested_cpu=0, runner_allowed_cpus=[0], cpu_governor="performance")
        runner = Path(__file__).with_name("transitus_perf.py")
        build = receipt("f" * 64)
        build["cargo_lock_sha256"] = sha256(BENCH.parent / "Cargo.lock")
        report = {
            "schema": "flux-transitus-performance-v3", "binary_sha256": "f" * 64, "build": build,
            "source": {"revision": "a" * 40, "tree": "c" * 40, "branch": "test",
                       "first_parent": "d" * 40,
                       "tracked_source_clean": True, "cargo_lock_sha256": build["cargo_lock_sha256"],
                       "prerequisite_relationship": "verified-ancestor"},
            "runner_sha256": sha256(runner), "runner_support_sha256": sha256(runner.with_name("transitus_capture.py")),
            "build_receipt_sha256": "e" * 64, "pairs_per_series": 100, "discarded_warmup_pairs": 5,
            "sessions_per_series": 2, "timing_requested": True, "controlled_host_attested": True,
            "paired_phase_detail_schema": 2, "bounds": LIMITS,
            "capture_settings": {"noise_budget_pct": 3.0, "backends": ["hir", "vm"],
                                 "optimization_policies": [0, 1]},
            "host_before": deepcopy(baseline), "host_after": deepcopy(baseline),
            "rss_provider": {"method": LINUX_RSS, "sha256": "b" * 64, "sentinel_sha256": "d" * 64,
                             "floor_bytes": 0, "floor_samples_bytes": [0, 0, 0]},
            "omitted_cases": [], "unrun_series": [], "rows": [], "qualification": {"status": "pass"},
        }
        tick = 0
        def observations(route, values, reverse, arms=("hir", "vm")):
            nonlocal tick
            tick += 2
            return {"route": route, "status": "complete", "begin_utc_unix_ns": tick,
                    "end_utc_unix_ns": tick + 1,
                    "pairs": [{"pair": i + 1,
                               "order": list(reversed(arms)) if reverse ^ bool(i % 2) else list(arms),
                               **{arm: dict(values[arm]) for arm in arms}} for i in range(100)]}

        with TemporaryDirectory() as directory:
            scratch = Path(directory)
            fixtures = {case.name: case for case in corpus(scratch)}
            fixtures, manifest = merge_manifest_cases(scratch, fixtures)
            report["fixture_manifest"] = manifest
            report["source"]["prerequisite"] = manifest["prerequisite_revision"]
            report["latency_class_by_case"] = {name: latency_rule(case)["workload_class"]
                                               for name, case in fixtures.items()}
            for name, case in fixtures.items():
                rule = latency_rule(case)
                for policy in (0, 1):
                    row = {"case": name, "optimize": policy, "status": "attributable",
                           **fixture_identity(case), "bounds": {**LIMITS, **case.env},
                           "audits": {}, "resource_profiles": {}, "sessions": [],
                           "latency_gate": {"status": "pass"}, "execution_median_gate": {"status": "pass"},
                           "aa_execution_gate": {"status": "pass"}, "process_rss_gate": {"status": "pass"}}
                    contract = witness(case, policy)
                    for backend in ("hir", "vm"):
                        row["audits"][backend] = {route: record(route, backend) for route in ("cli", "phases", "profile")}
                        if backend == "vm":
                            for proof in row["audits"][backend].values():
                                for path in contract.positive:
                                    proof["paths"].setdefault(path, 1)
                                proof["paths"].update(dict(contract.exact))
                                proof["startup"] = startup_witness(name, policy)
                        row["resource_profiles"][backend] = {
                            "work_units": 178 if name == CONTEXTUAL_TRAVERSAL else 1, "input_bytes": len(case.stdin),
                            "output_bytes": len(case.stdout), "tracked_peak_bytes": 1,
                        }
                    for index in range(2):
                        reverse = bool(policy) ^ bool(index % 2)
                        phase_values = dict.fromkeys(("wall_ns", *PHASES), 100)
                        cli_values = {"cli_wall_ns": 100}
                        values = cli_values if rule["route"] == "cli" else phase_values
                        data = {"latency": observations(rule["route"], dict.fromkeys(("hir", "vm"), values), reverse)}
                        if rule["route"] == "cli":
                            data["execution"] = observations("phases", dict.fromkeys(("hir", "vm"), phase_values), reverse)
                        data["rss"] = observations("ordinary-cli-wait4", {
                            arm: {"process_peak_rss_bytes": 1000, "rss_above_launch_floor": True}
                            for arm in ("hir", "vm")}, reverse)
                        data["rss"]["provider"] = LINUX_RSS
                        data["aa_execution"] = observations("phases", dict.fromkeys(("a", "b"), phase_values), reverse, ("a", "b"))
                        if rule["route"] == "cli":
                            data["aa_short_cli"] = observations("cli", dict.fromkeys(("a", "b"), cli_values), reverse, ("a", "b"))
                        data["phase_detail_v2"] = observations("phases-with-opt-in-schema-2", {
                            arm: parse_attribution(detail_v2_text(arm), arm, 2) for arm in ("hir", "vm")}, reverse)
                        data["phase_detail_v2"]["detail_schema"] = 2
                        row["sessions"].append({"index": index + 1, "warmup_pairs_per_series": 5, "series": data,
                                                "execution_series": "execution" if rule["route"] == "cli" else "latency",
                                                "host_before": deepcopy(baseline), "host_after": deepcopy(baseline)})
                    report["rows"].append(row)
        return report

    def validate(self, report):
        # Tiny deterministic bootstrap count keeps protocol unit tests fast.
        # Real validation uses the production constant of 4,000 resamples.
        with patch("transitus_capture.FERRUM_BOOTSTRAPS", 20), \
                patch("transitus_perf.tool_output", side_effect=lambda argv, **_: "c" * 40
                      if argv[-1].endswith("^{tree}") else "d" * 40), \
                patch("transitus_perf.prerequisite_relation", return_value="verified-ancestor"):
            return validate_qualification_report(report, "a" * 40, "f" * 64)

    def test_missing_candidate_git_objects_and_false_ancestry_are_rejected(self):
        report = self.passing_report()
        with patch("transitus_perf.tool_output", return_value=None):
            with self.assertRaisesRegex(ValueError, "Git objects"):
                validate_qualification_report(report, "a" * 40, "f" * 64)
        with patch("transitus_perf.tool_output", side_effect=["c" * 40, "d" * 40]), \
                patch("transitus_perf.prerequisite_relation", return_value="not-an-ancestor"):
            with self.assertRaisesRegex(ValueError, "ancestry"):
                validate_qualification_report(report, "a" * 40, "f" * 64)

    def test_full_raw_matrix_is_recomputed_instead_of_trusting_summary_verdicts(self):
        report = self.passing_report()
        report["qualification"]["status"] = "red"
        report["rows"][0]["latency_gate"]["status"] = "fail"
        result = self.validate(report)
        self.assertEqual(result["status"], "pass")
        self.assertEqual(result["cases"], len(CASE_CLASSES) + 5)

    def test_partial_reclassified_duplicate_or_foreign_candidate_evidence_is_rejected(self):
        original = self.passing_report()
        def omitted(report):
            report["omitted_cases"] = ["fused-comparison"]
        def missing(report):
            report["rows"].pop()
        def duplicate(report):
            report["rows"][-1] = deepcopy(report["rows"][0])
        def reclassified(report):
            report["latency_class_by_case"]["fused-comparison"] = "short"
        def foreign(report):
            report["build"]["revision"] = "0" * 40
        for change in (omitted, missing, duplicate, reclassified, foreign):
            with self.subTest(change=change.__name__):
                report = deepcopy(original)
                change(report)
                with self.assertRaises(ValueError):
                    self.validate(report)

    def test_forged_passing_summaries_cannot_hide_raw_latency_execution_rss_or_noise_failures(self):
        original = self.passing_report()
        for name, arm, key, value, error in [
                ("latency", "vm", "cli_wall_ns", 3_000_101, "latency threshold"),
                ("execution", "vm", "eval_ns", 111, "execution median"),
                ("rss", "vm", "process_peak_rss_bytes", 1101, "physical peak RSS"),
                ("aa_execution", "b", "eval_ns", 109, "A/A control")]:
            with self.subTest(series=name):
                report = deepcopy(original)
                for pair in report["rows"][0]["sessions"][0]["series"][name]["pairs"]:
                    pair[arm][key] = value
                with self.assertRaisesRegex(ValueError, error):
                    self.validate(report)

    def test_internally_stable_changed_session_is_rejected_after_global_controls_recover(self):
        report = self.passing_report()
        session = report["rows"][0]["sessions"][0]
        for position in ("host_before", "host_after"):
            session[position]["cpu_governor"] = "powersave"
        self.assertEqual(report["host_before"], report["host_after"])
        with self.assertRaisesRegex(ValueError, "run baseline"):
            self.validate(report)
        observed = {"gates": {}}
        with patch("transitus_perf.host_snapshot", side_effect=[session["host_before"], session["host_after"]]):
            with session_host_controls(observed, 0, report["host_before"]):
                pass
        self.assertEqual(observed["gates"]["host_controls"]["status"], "fail")
        self.assertEqual(observed["gates"]["host_controls"]["changed_controls"], ["cpu_governor"])

    def test_partial_order_corruption_missing_costs_and_hir_entries_remain_unqualified(self):
        original = self.passing_report()
        def partial(report):
            report["rows"][0]["sessions"][0]["series"]["latency"]["pairs"].pop()
        def order(report):
            report["rows"][0]["sessions"][0]["series"]["latency"]["pairs"][1]["order"] = ["hir", "vm"]
        def missing_detail(report):
            report["rows"][0]["sessions"][0]["series"].pop("phase_detail_v2")
        def malformed_detail(report):
            report["rows"][0]["sessions"][0]["series"]["phase_detail_v2"]["pairs"][0]["vm"]["runtime_other_ns"] = 10
        def fallback(report):
            report["rows"][0]["audits"]["vm"]["cli"]["hir_eval_entries"] = 1
        for change in (partial, order, missing_detail, malformed_detail, fallback):
            with self.subTest(change=change.__name__):
                report = deepcopy(original)
                change(report)
                with self.assertRaises(ValueError):
                    self.validate(report)

    def test_cost_decomposition_exposes_unmeasured_costs_without_inventing_kernel_time(self):
        row = {"sessions": [{"series": {"phase_detail_v2": {"status": "complete", "distribution": {
            arm: {"executable_lowering_ns": {"median": 1, "p95_nearest_rank": 2},
                  "executable_verification_ns": {"median": 3, "p95_nearest_rank": 4},
                  "runtime_startup_ns": {"median": 5, "p95_nearest_rank": 6}} for arm in ("hir", "vm")}}}}]}
        result = cost_decomposition(row)
        self.assertEqual(set(result), set(COST_BOUNDARIES))
        self.assertEqual(result["startup"]["status"], "measured")
        self.assertEqual(result["kernel_execution"]["status"], "unavailable")
        self.assertNotIn("sessions", result["kernel_execution"])
        self.assertEqual(cost_decomposition({})["lowering"]["status"], "unqualified")


if __name__ == "__main__":
    unittest.main()
