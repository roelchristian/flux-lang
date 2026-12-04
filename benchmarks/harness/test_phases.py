#!/usr/bin/env python3
"""Phase schema negatives; optionally exercise a real linked Flux probe."""

import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from embedding.phase_runner import BUILD_SCHEMA, PROBE_SCHEMA, read_build, read_probe


COMPILE = f"{PROBE_SCHEMA}\tcompile\t1\t1\n0\t1000\t100\t200\t300\t350\t2\n"
PREPARED = (
    f"{PROBE_SCHEMA}\tprepared\t2\t1\t1\t0\t23\n"
    "0\tBA\t125\t240\t34\t10\t15\t9952\t3\n"
    "1\tAB\t180\t270\t34\t10\t15\t9952\t3\n"
)


def parse(data, *, prepared=False):
    return read_probe(data.encode("ascii"), kind="prepared" if prepared else "compile",
                      rounds=2 if prepared else 1, warmups=1, policy=0, status=23)


class ProtocolTest(unittest.TestCase):
    def test_compile_reports_disjoint_intervals_and_fragment_count(self):
        row, = parse(COMPILE)
        self.assertEqual(row["compile_wall_ns"], 1000)
        self.assertEqual(row["load_parse_ns"], 100)
        self.assertEqual(row["elaboration_ns"], 350)
        self.assertEqual(row["source_fragments"], 2)

    def test_prepared_reports_single_admission_and_paired_samples(self):
        rows = parse(PREPARED, prepared=True)
        self.assertEqual([row["order"] for row in rows], ["BA", "AB"])
        self.assertEqual([row["a_ns"] for row in rows], [125, 180])
        self.assertEqual([row["b_ns"] for row in rows], [240, 270])
        self.assertEqual(rows[0]["work_units"], rows[1]["work_units"])

    def test_compile_validation_rejects_impossible_intervals_and_truncation(self):
        for bad in (COMPILE.replace("1000", "100"), COMPILE[:-1],
                    COMPILE.replace("\t2\n", "\t0\n"), COMPILE + COMPILE):
            with self.assertRaises(ValueError):
                parse(bad)

    def test_prepared_validation_rejects_duplicate_unbalanced_and_mismatched_rows(self):
        for bad in (PREPARED.replace("0\tBA", "0\tAB"),
                    PREPARED.replace("1\tAB", "0\tAB"),
                    PREPARED.replace("\t1\t1\t0\t23", "\t1\t2\t0\t23"),
                    PREPARED.replace("\t1\t1\t0\t23", "\t1\t1\t1\t23"),
                    PREPARED.replace("\t1\t1\t0\t23", "\t1\t1\t0\t0"),
                    PREPARED.replace("\t125\t240", "\t0\t240")):
            with self.assertRaises(ValueError):
                parse(bad, prepared=True)

    def test_build_receipt_must_bind_exact_probe(self):
        with TemporaryDirectory() as temp:
            receipt = Path(temp, "build.json")
            data = {"schema": BUILD_SCHEMA, "probe_sha256": "9"*64,
                    "driver_source_sha256": "7"*64, "library_sha256": "8"*64,
                    "library_revision_attested": "6"*40, "library_profile_attested": "debug",
                    "rustc_vv": "rustc build\nrelease: 1.85.0",
                    "native_target": "x86_64-unknown-linux-gnu", "self_test": "pass"}
            receipt.write_text(json.dumps(data), encoding="utf-8")
            self.assertEqual(read_build(receipt, "9"*64), data)
            with self.assertRaisesRegex(ValueError, "SHA mismatch"):
                read_build(receipt, "a"*64)
            del data["library_revision_attested"]
            receipt.write_text(json.dumps(data), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "missing build provenance"):
                read_build(receipt, "9"*64)


@unittest.skipUnless(os.environ.get("FERRUM_PHASE_TEST_PROBE"), "linked probe not provided")
class LinkedProbeTest(unittest.TestCase):
    def run_probe(self, *args):
        return subprocess.run([os.environ["FERRUM_PHASE_TEST_PROBE"], *args],
                              capture_output=True, timeout=30, check=False)

    def test_one_admission_observes_fresh_input_and_nonzero_status(self):
        proc = self.run_probe("self-test")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stdout, f"{PROBE_SCHEMA}\tself-test\t1\t16\t32\n".encode("ascii"))
        self.assertFalse(proc.stderr)

    def test_compile_is_not_evaluation_even_with_fatal_body(self):
        with TemporaryDirectory() as temp:
            root = Path(temp)
            source, expected, stdin = (root / name for name in ("bad.flx", "expected", "stdin"))
            source.write_text("!^ =>\n    ! print (// 1z 0z)\n", encoding="ascii")
            for path in (expected, stdin):
                path.write_bytes(b"")
            proc = self.run_probe("compile", source, "1", "1")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            read_probe(proc.stdout, kind="compile", rounds=1, warmups=1)
            proc = self.run_probe("prepared", source, expected, stdin, "0", "1", "1", "0")
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn(b"division by zero", proc.stderr)
            self.assertFalse(proc.stdout)

    def test_wrong_independent_output_is_not_timed_as_success(self):
        with TemporaryDirectory() as temp:
            root = Path(temp)
            source, expected, stdin = (root / name for name in ("entry.flx", "expected", "stdin"))
            source.write_text("!^ =>\n    ! print 2z\n    23n\n", encoding="ascii")
            stdin.write_bytes(b"")
            expected.write_bytes(b"2\n")
            proc = self.run_probe("prepared", source, expected, stdin, "23", "1", "2", "1")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            rows = read_probe(proc.stdout, kind="prepared", rounds=2, warmups=1, policy=1, status=23)
            self.assertEqual([r["output_bytes"] for r in rows], [2, 2])
            expected.write_bytes(b"wrong\n")
            proc = self.run_probe("prepared", source, expected, stdin, "23", "1", "2", "1")
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn(b"oracle mismatch", proc.stderr)
            self.assertFalse(proc.stdout)

    def test_runner_checked_cli_uses_multifile_source_and_fresh_evaluator(self):
        driver = Path(__file__).resolve().parents[1] / "embedding" / "phase_runner.py"
        command = [sys.executable, "-B", str(driver),
                   "run", os.environ["FERRUM_PHASE_TEST_PROBE"], "--case", "module-loading/small",
                   "--rounds", "2", "--warmups", "1", "--policy", "0"]
        proc = subprocess.run(command, capture_output=True, timeout=30, check=False)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        result = json.loads(proc.stdout)
        self.assertFalse(result["certified"])
        row, = result["rows"]
        self.assertEqual(len(row["compile"]["samples"]), 2)
        self.assertEqual(row["compile"]["samples"][0]["source_fragments"], 2)
        self.assertEqual(row["prepared"][0]["admissions"], 1)
        self.assertEqual(row["prepared"][0]["executions_checked"], 6)


if __name__ == "__main__":
    unittest.main()
