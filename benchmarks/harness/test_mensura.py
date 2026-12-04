#!/usr/bin/env python3
"""Logic tests and subprocess-level negative control for the Ferrum runner."""

import json
import math
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from unittest.mock import patch

from harness import runner as run
from harness.common import paired_samples
from harness.corpus import cases, generate
from harness.protocol import (certification_blockers, profile_mismatches, read_build_receipt,
                      read_profile, regression_readout, runtime_environment, samples,
                      summarize)


def compared(left, right, count=22):
    return [{"order": "AB" if i % 2 == 0 else "BA", "a_ns": left, "b_ns": right}
            for i in range(count)]


def stats(rows):
    return summarize(rows, seed=0, resamples=200)


def receipt():
    return {"schema": "flux-ferrum-build-v1", "revision": "0" * 40,
            "binary_sha256": "a" * 64, "cargo_lock_sha256": "e" * 64,
            "rustc_vv": "rustc 1.85.0\nrelease: 1.85.0",
            "cargo_version": "cargo 1.85.0",
            "target": "x86_64-unknown-linux-gnu", "profile": "release",
            "rustflags": [], "locked": True, "clean": True}


class CorpusTest(unittest.TestCase):
    def test_generated_scale_is_deterministic_and_has_distinct_independent_outputs(self):
        with TemporaryDirectory() as first, TemporaryDirectory() as second:
            c, d = (cases(Path(folder)) for folder in (first, second))
            self.assertGreaterEqual(len(c), 59)
            self.assertEqual(len({x.id for x in c}), len(c))
            for a, b in zip(c, d):
                self.assertEqual(a.id, b.id)
                self.assertEqual(a.source.read_bytes(), b.source.read_bytes())
                self.assertEqual(a.expected, b.expected)
                self.assertEqual([x.read_bytes() for x in a.inputs],
                                 [x.read_bytes() for x in b.inputs])
            self.assertGreater(len({x.expected for x in c if x.family == "complex-arithmetic"}), 1)
            self.assertEqual(generate("matrix-contraction", 2)[1], b"[2 2]\n11\n25\n")

    def test_unmatched_selector_fails(self):
        with TemporaryDirectory() as folder:
            with self.assertRaisesRegex(ValueError, "selector matched nothing"):
                run.choose_cases(Path(folder), ["rest-of-world/*"])

    def test_group_and_scale_selection_are_intersected(self):
        with TemporaryDirectory() as folder:
            selected = run.choose_cases(Path(folder), [], ["tensor"], "large")
            self.assertEqual({case.family for case in selected}, {"strided-tensor", "matrix-contraction"})
            self.assertTrue(all(case.size == "large" for case in selected))
        with TemporaryDirectory() as folder:
            with self.assertRaisesRegex(ValueError, "no cases in common"):
                run.choose_cases(Path(folder), ["tail-recursion/*"], ["tensor"], "large")


class TimingTest(unittest.TestCase):
    def test_sampler_exposes_successful_partial_pair_on_failure(self):
        observations = []

        def failed():
            raise RuntimeError("stopped")

        with self.assertRaisesRegex(RuntimeError, "stopped"):
            paired_samples((lambda: 17, failed), 2, warmup=False,
                           on_sample=lambda *row: observations.append(row))
        self.assertEqual(observations, [(0, 0, 17)])

    def test_warmups_discarded_and_order_balanced_in_both_directions(self):
        for reverse in (False, True):
            calls = []

            def call(letter):
                calls.append(letter)
                return len(calls)

            result = samples(lambda: call("A"), lambda: call("B"), 22, 2, reverse)
            self.assertEqual(len(calls), 48)
            self.assertEqual(sum(row["order"] == "AB" for row in result), 11)
            self.assertEqual(result[0], {"a_ns": 6 if reverse else 5,
                                         "b_ns": 5 if reverse else 6,
                                         "order": "BA" if reverse else "AB"})
            self.assertEqual([calls[4+i:6+i] for i in range(0, 44, 2)],
                             [list(row["order"]) for row in result])

    def test_summary_is_paired_and_order_stratified(self):
        rows = [{"order": "AB", "a_ns": 10, "b_ns": 20},
                {"order": "BA", "a_ns": 10000, "b_ns": 5000}]
        result = stats(rows)
        self.assertAlmostEqual(result["paired_median_log_ratio"], 0)
        self.assertEqual(result["a_median_ns"], 5005)
        for bound in result["paired_95pct_ci_log_ratio"]:
            self.assertAlmostEqual(bound, 0)
        self.assertAlmostEqual(result["p90_absolute_log_ratio"], math.log(2))
        with self.assertRaisesRegex(ValueError, "positive integer"):
            stats(compared(0, 1))

    def test_a_a_noise_and_practical_threshold_both_matter(self):
        aa = stats(compared(100, 100))
        for scale, verdict in [(90, "improvement"), (110, "regression"), (102, "unresolved")]:
            self.assertEqual(regression_readout(aa, stats(compared(100, scale)), 3)["verdict"], verdict)
        noisy = compared(100, 120)
        for row in noisy[::2]:
            row["b_ns"] = 80
        self.assertEqual(regression_readout(stats(noisy), stats(compared(100, 90)), 3)["verdict"],
                         "inconclusive")
        biased = regression_readout(stats(compared(100, 101)), stats(compared(100, 90)), 3)
        self.assertIn("A/A interval", biased["reason"])

    def test_build_receipt_is_bound_to_binary_and_attestation(self):
        document = receipt()
        with TemporaryDirectory() as folder:
            file = Path(folder, "receipt.json")
            file.write_text(json.dumps(document), encoding="utf-8")
            self.assertEqual(read_build_receipt(file, "a"*64), document)
            with self.assertRaisesRegex(ValueError, "does not match executable"):
                read_build_receipt(file, "b"*64)
            file.write_text('{"schema":3, "schema":4}', encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
                read_build_receipt(file, "a"*64)
        self.assertEqual(certification_blockers(document, document, cpu=1, controlled=True,
                                                count=22, warmup=2, check_only=False), [])
        self.assertIn("need at least 21 pairs", certification_blockers(
            document, document, cpu=1, controlled=True, count=21, warmup=2, check_only=False)[0])
        self.assertNotEqual(certification_blockers(
            document, {**document, "profile": "debug", "target": "other"},
            cpu=None, controlled=False, count=22, warmup=2, check_only=False), [])

    def test_environment_and_profiles_are_explicit(self):
        with patch.dict(os.environ, {"FLUX_OPTIMIZE": "wrong", "FLUX_REGISTRUM": "1", "LD_PRELOAD": "bad"}):
            env = runtime_environment(0, {"FLUX_MAX_WORK": "100"})
        self.assertEqual(env["FLUX_OPTIMIZE"], "0")
        self.assertEqual(env["FLUX_MAX_WORK"], "100")
        self.assertNotIn("FLUX_REGISTRUM", env)
        self.assertNotIn("LD_PRELOAD", env)
        row = read_profile(b"Resource profile\nwork_units\t3\ninput_bytes\t0\noutput_bytes\t2\n")
        other = {**row, "work_units": 4}
        self.assertEqual(profile_mismatches(row, other, compare_work=False), {})
        self.assertEqual(profile_mismatches(row, other, compare_work=True), {"work_units": [3, 4]})
        for body in (b"not a profile", b"Resource profile\nwork_units\t2\n",
                     b"Resource profile\nwork_units\t2\nwork_units\t3\n"):
            with self.assertRaises(ValueError):
                read_profile(body)


@unittest.skipUnless(os.name == "posix", "POSIX executable mock")
class CliTest(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.dir = Path(self.temp.name)
        self.a = self.fake("baseline")
        self.b = self.fake("candidate")

    def fake(self, name, stdout=b"528\n", work=42):
        binary = self.dir / name
        lines = (
            f"#!{sys.executable}\n"
            "import os, sys\n"
            "if sys.argv[1] == '--version': print('fixture binary'); sys.exit(0)\n"
            "assert os.environ['FLUX_OPTIMIZE'] in ('0', '1')\n"
            "assert 'FLUX_REGISTRUM' not in os.environ\n"
            f"sys.stdout.buffer.write({stdout!r})\n"
            "if sys.argv[1] == 'profile':\n"
            f"    sys.stderr.write('Resource profile\\nwork_units\\t{work}\\n"
            "input_bytes\\t0\\noutput_bytes\\t4\\n')\n"
        )
        binary.write_text(lines, encoding="ascii")
        binary.chmod(0o755)
        return binary

    def run_case(self, *extra):
        process = subprocess.run(
            [sys.executable, "-B", str(Path(run.__file__).parents[1] / "run.py"),
             "--mode", "qualification", "--baseline", self.a, "--candidate", self.b, "--case",
             "tail-recursion/small", "--policy", "1", "--pairs", "2", "--warmup", "0",
             "--bootstrap", "200", *extra],
            capture_output=True, text=True, check=False, timeout=30,
        )
        self.assertFalse(process.stderr, process.stderr)
        return process.returncode, json.loads(process.stdout)

    def test_cli_shared_report_and_require_certified_fail_closed(self):
        status, report = self.run_case()
        self.assertEqual(status, 0)
        self.assertFalse(report["certified"])
        self.assertEqual(report["errors"], [])
        work = report["workloads"][0]
        self.assertEqual(work["independent_oracle"], "pass")
        self.assertEqual(work["interpretation"], "observation-only")
        self.assertEqual(len(work["series"]["aa"]), 2)
        self.assertEqual(len(work["series"]["ab"]), 2)
        self.assertEqual(self.run_case("--require-certified")[0], 3)

    def test_a_a_does_not_hide_failed_candidate_oracle(self):
        self.b = self.fake("candidate", b"999\n")
        status, result = self.run_case("--check-only")
        self.assertEqual(status, 1)
        self.assertEqual(result["workloads"], [])
        self.assertIn("expected exit 0 and exact stdout", result["errors"][0]["reason"])

    def test_single_binary_development_run_has_no_comparison_or_release_receipts(self):
        process = subprocess.run(
            [sys.executable, "-B", str(Path(run.__file__).parents[1] / "run.py"), self.a,
             "--case", "tail-recursion/small", "--size", "small", "--pairs", "2", "--warmup", "0"],
            capture_output=True, text=True, check=False, timeout=30,
        )
        self.assertEqual(process.returncode, 0, process.stderr or process.stdout)
        report = json.loads(process.stdout)
        self.assertEqual(report["mode"], "development")
        self.assertFalse(report["comparison"])
        self.assertFalse(report["certified"])
        self.assertEqual(set(report["artifacts"]), {"candidate"})
        row, = report["workloads"]
        self.assertEqual(set(row["series"]), {"single"})
        self.assertEqual(len(row["series"]["single"]), 2)
        self.assertNotIn("analysis", row)

    def test_unmatched_work_is_a_failure_unless_explicitly_observed(self):
        self.b = self.fake("candidate", work=43)
        status, result = self.run_case("--check-only")
        self.assertEqual(status, 1)
        self.assertIn("observable resource profile differs", result["errors"][0]["reason"])
        status, result = self.run_case("--check-only", "--allow-work-change")
        self.assertEqual(status, 0)
        self.assertFalse(result["workloads"][0]["work_units_comparable"])
        self.assertFalse(result["certified"])


if __name__ == "__main__":
    unittest.main()
