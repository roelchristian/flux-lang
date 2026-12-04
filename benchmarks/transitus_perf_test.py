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

from transitus import (
    Case, COUNTS, PHASES, REFERENCE_BOUNDARY, REFERENCE_ENV, REFERENCE_MODE, REFERENCE_REFUSALS,
    Witness,
)
from transitus_perf import (COMPOSED, corpus, identify_binary, main, ownership, parse_phase, require_release, samples,
                             series, witness, witness_summary)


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


class AttributionTests(unittest.TestCase):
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
        self.assertIn("strict_fold_vm_returns", keys)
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

    def fake_runner(self, *, altered_work=False):
        calls = []

        def run(cmd, *, env, timeout, input, capture_output):
            self.assertEqual(cmd[:2], [Path("/pinned/flux"), "--backend"])
            backend = cmd[2]
            route = cmd[3] if cmd[3] in {"phases", "profile"} else "cli"
            sidecar = env.get("FLUX_BACKEND_AUDIT")
            calls.append((backend, route, bool(sidecar), env["FLUX_OPTIMIZE"]))
            if sidecar:
                self.assertEqual(env[REFERENCE_ENV], "strict" if backend == "vm" else "observe")
                Path(sidecar).write_text(json.dumps(record(route, backend)) + "\n", encoding="ascii")
            else:
                self.assertNotIn(REFERENCE_ENV, env)
            stderr = b""
            if route == "phases":
                stderr = phase_text()
            elif route == "profile":
                work = 12 if not altered_work or backend == "hir" else 13
                stderr = (
                    f"Resource profile\nwork_units\t{work}\ntracked_peak_bytes\t80\n"
                    "input_bytes\t0\noutput_bytes\t3\n"
                ).encode("ascii")
            return subprocess.CompletedProcess(cmd, 0 if route == "phases" else 7, b"ok\n", stderr)

        return calls, run

    def one_series(self, altered=False):
        calls, run = self.fake_runner(altered_work=altered)
        with TemporaryDirectory() as directory:
            root = Path(directory)
            file = root / "case.flx"
            file.write_bytes(b"! =>\n    7n\n")
            proof = root / "proof"
            proof.mkdir()
            case = Case("test", (str(file),), b"ok\n", status=7)
            with patch("transitus_perf.subprocess.run", side_effect=run):
                if altered:
                    with self.assertRaisesRegex(ValueError, "logical work"):
                        series(Path("/pinned/flux"), case, 1, proof, 2, 1, 30, False)
                    return None, calls
                result = series(Path("/pinned/flux"), case, 1, proof, 2, 1, 30, False)
                return result, calls

    def test_all_ownership_and_resource_probes_are_separate_from_samples(self):
        result, calls = self.one_series()
        self.assertEqual(len(result["timing"]["pairs"]), 2)
        self.assertEqual(set(result["audits"]), {"hir", "vm"})
        self.assertEqual([row[0] for row in calls[6:]], ["vm", "hir", "vm", "hir", "hir", "vm"])
        self.assertTrue(all(row[2] for row in calls[:6]))
        self.assertTrue(all(row[1:] == ("phases", False, "1") for row in calls[6:]))
        self.assertEqual(result["resource_profiles"]["vm"]["tracked_peak_bytes"], 80)

    def test_semantic_budget_drift_never_gets_timed(self):
        _, calls = self.one_series(altered=True)
        self.assertEqual(len(calls), 6)
        self.assertTrue(all(row[2] for row in calls))

    def test_incomplete_policy_gets_no_timing_and_makes_the_report_fail(self):
        from common import sha256
        with TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "flux"
            binary.write_bytes(b"test artifact")
            binary.chmod(0o755)
            build = root / "artifact.json"
            build.write_text(json.dumps(receipt(sha256(binary))), encoding="ascii")
            output = io.StringIO()
            case = Case("probe", ("case.flx",), b"")
            with redirect_stdout(output), patch("transitus_perf.corpus", return_value=iter([case])), \
                    patch("transitus_perf.identify_binary", return_value="Flux test"), \
                    patch("transitus_perf.series", side_effect=[
                        {"case": "probe", "optimize": 0},
                        ValueError("vm phases: no regular audit"),
                    ]):
                rc = main([str(binary), "--build-receipt", str(build), "--check-only"])
            report = json.loads(output.getvalue())
            self.assertEqual(rc, 1)
            self.assertEqual(report["status"], "incomplete")
            self.assertFalse(report["cutover_authorized"])
            self.assertEqual(report["rows"][1]["status"], "incomplete")
            self.assertNotIn("timing", report["rows"][1])


if __name__ == "__main__":
    unittest.main()
