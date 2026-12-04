"""Ferrum optional counter tests; live PMU permissions are not required."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from unittest.mock import patch

from harness import counters as c


class ParserTests(unittest.TestCase):
    def test_semicolon_statistics_preserve_zero_big_counts_and_units(self):
        rows = c.parse_perf_stat(
            "# started description\n"
            "9007199254740997;;cycles:u;40400;100.00;;\n"
            "0;;instructions:u;40400;100.00;;\n"
            "0.0040;seconds;time elapsed;40400;100.00\n"
            "1;;their-event;77;100.00\n", c.GROUPS[0].events)
        self.assertEqual([r.value for r in rows], [9007199254740997, 0])
        self.assertEqual([r.status for r in rows], ["ok", "ok"])
        self.assertEqual(c.derived_ratios((c.PerfPass("core", "ok", rows),))[
            "instructions_per_cycle"], 0.0)

    def test_missing_low_quality_and_hybrid_rows_never_fabricate_values(self):
        requested = ("cycles:u", "instructions:u", "branches:u", "branch-misses:u",
                     "page-faults", "context-switches", "L1-dcache-load-misses:u")
        rows = c.parse_perf_stat(
            "123;;cpu_core/cycles/u;175;100.00\n"
            "456;;cpu_atom/cycles/u;500;100.00\n"
            "40;;instructions:u;198;99.99\n"
            "<not supported>;;branch-instructions:u;0;0.00\n"
            "<not counted>;;branch-misses:u;0;0.00\n"
            "3.5;;faults;332;100.00\n"
            "9;;cs;332;\n", requested)
        self.assertEqual([row.status for row in rows], [
            "ambiguous", "multiplexed", "not_supported", "not_counted",
            "malformed", "coverage_unavailable", "missing",
        ])
        self.assertTrue(all(row.value is None for row in rows))
        self.assertEqual(rows[1].reported_value, 40)
        self.assertEqual(rows[1].running_percent, 99.99)

    def test_hybrid_kernel_only_and_unknown_pmu_names_are_excluded(self):
        events = c.GROUPS[0].events
        rows = c.parse_perf_stat(
            "3;;cpu_core/cycles/k;300;100.00\n"
            "2;;arbitrary/instructions/u;300;100.00\n", events)
        self.assertEqual([row.status for row in rows], ["missing", "missing"])

    def test_full_coverage_runtime_equality_and_denominator_required_for_ratios(self):
        def ratio(data):
            rows = c.parse_perf_stat(data, c.GROUPS[0].events)
            return c.derived_ratios((c.PerfPass("core", "ok", rows),))[
                "instructions_per_cycle"]
        self.assertIsNone(ratio("0;;cycles:u;73;100%\n2;;instructions:u;73;100%"))
        self.assertIsNone(ratio("1;;cycles:u;74;100%\n2;;instructions:u;73;100%"))
        self.assertIsNone(ratio("1;;cycles:u;0;100%\n2;;instructions:u;0;100%"))
        self.assertEqual(ratio("1;;cycles:u;73;100%\n2.00;;instructions:u;73;100%"), 2.0)


class DriverTests(unittest.TestCase):
    def test_deny_probe_and_never_attempt_hardware_on_workload(self):
        calls = []

        def mock_capture(argv, *, cwd, env, timeout_s, rss=False):
            calls.append((tuple(argv), rss, env["LC_ALL"]))
            if rss:
                return c.Execution(0, b"ok", b"", 1000, 42, "linux_wait4_ru_maxrss")
            path = Path(argv[argv.index("-o") + 1])
            path.write_text("Error: No permission to enable cycles:u event.\n")
            return c.Execution(255, b"", b"", 321, None, None)

        with patch.object(c.shutil, "which", side_effect=lambda x, **_: "/tools/" + x):
            result = c.measure(["flux", "script.flx"], env={"LC_ALL": "fr_FR.UTF-8"},
                               expected_stdout=b"ok", capture=mock_capture)
        self.assertEqual(len(calls), 3)
        self.assertEqual(calls[0], (("flux", "script.flx"), True, "C"))
        self.assertEqual(calls[1][0][-2:], ("--", "/tools/true"))
        self.assertEqual(calls[2][0][-2:], ("--", "/tools/true"))
        self.assertIn("page-faults", calls[2][0])
        self.assertEqual(result.perf.reason, "permission_denied")
        self.assertTrue(all(p.status == "permission_denied" for p in result.passes))
        record = json.loads(json.dumps(result.to_record()))
        self.assertTrue(all(row["value"] is None for p in record["passes"] for row in p["counters"]))
        self.assertEqual(record["timing"]["peak_rss_kib"], 42)

    def test_software_can_be_measured_without_hardware_permission(self):
        calls = []

        def mock_capture(argv, *, cwd, env, timeout_s, rss=False):
            calls.append(tuple(argv))
            if rss:
                return c.Execution(0, b"", b"", 123, 42, "linux_wait4_ru_maxrss")
            path = Path(argv[argv.index("-o") + 1])
            if "{cycles:u,instructions:u}" in argv:
                path.write_text("Error: No permission to enable cycles:u event.")
                return c.Execution(255, b"", b"", 321, None, None)
            if "page-faults" in argv:
                path.write_text("43;;page-faults;1400;100.00\n5;;context-switches;1400;100.00")
                return c.Execution(0, b"", b"", 321, None, None)
            self.fail(f"unexpected hardware after denied probe: {argv!r}")

        with patch.object(c.shutil, "which", side_effect=lambda x, **_: "/tools/" + x):
            result = c.measure(["flux"], capture=mock_capture)
        self.assertEqual(result.perf.status, "software_only")
        self.assertEqual(len(calls), 4)
        self.assertTrue(all(p.status == "permission_denied" for p in result.passes[:-1]))
        self.assertEqual([row.value for row in result.passes[-1].counters], [43, 5])

    @unittest.skipUnless(sys.platform.startswith("linux"), "only Linux runs perf")
    def test_real_subprocess_transport_with_a_controlled_fake_perf_cli(self):
        with tempfile.TemporaryDirectory() as d:
            script = Path(d) / "perf"
            script.write_text(
                f"#!{sys.executable}\n"
                "from pathlib import Path\nimport os, subprocess, sys\n"
                "args = sys.argv[1:]\n"
                "assert os.environ['LC_ALL'] == 'C'\n"
                "output = Path(args[args.index('-o') + 1])\n"
                "events = [x for i, flag in enumerate(args) if flag == '-e' "
                "for x in args[i + 1].strip('{}').split(',')]\n"
                "code = subprocess.run(args[args.index('--') + 1:]).returncode\n"
                "output.write_text('\\n'.join(f'7;;{event};139;100.00' for event in events))\n"
                "raise SystemExit(code)\n"
            )
            script.chmod(0o700)
            capability = c.probe_perf(executable=str(script))
            self.assertEqual(capability.status, "ready")
            result = c.measure([sys.executable, "-c", "print(42)"], expected_stdout=b"42\n",
                               probe=capability, groups=c.GROUPS[:2])
            self.assertEqual([p.status for p in result.passes], ["ok", "ok"])
            self.assertEqual(result.to_record()["ratios"]["instructions_per_cycle"], 1.0)
            self.assertGreater(result.execution.peak_rss_kib, 0)

    def test_small_hardware_groups_branch_local_ratios_and_environment(self):
        calls = []

        def mock_capture(argv, *, cwd, env, timeout_s, rss=False):
            calls.append((tuple(argv), cwd, env.copy(), rss))
            if rss:
                return c.Execution(42, b"ok", b"", 950, 300, "linux_wait4_ru_maxrss")
            output = Path(argv[argv.index("-o") + 1])
            measurement = []
            for i, flag in enumerate(argv):
                if flag == "-e":
                    for event in argv[i + 1].strip("{}").split(","):
                        values = {"cycles:u": 4, "instructions:u": 8,
                                  "branches:u": 10, "branch-misses:u": 1}
                        measurement.append(f"{values.get(event, 9)};;{event};111;100.00")
            output.write_text("\n".join(measurement))
            return c.Execution(42, b"ok", b"", 1500, None, None)

        result = c.measure(["flux", "run-hir", "test.flx"], cwd="/fixtures",
                           env={"LC_ALL": "fr_FR.UTF-8", "SAMPLE": "1"},
                           expected_status=42, expected_stdout=b"ok",
                           probe=c.PerfProbe("ready", executable="/fake/perf"), capture=mock_capture)
        commands = [call[0] for call in calls[1:]]
        self.assertEqual(len(commands), 7)
        self.assertIn("{cycles:u,instructions:u}", commands[0])
        self.assertIn("{branches:u,branch-misses:u}", commands[1])
        self.assertIn("L1-dcache-load-misses:u", commands[2])
        self.assertNotIn("LLC-load-misses:u", commands[2])
        self.assertIn("dTLB-load-misses:u", commands[5])
        self.assertIn("page-faults", commands[6])
        self.assertIn("context-switches", commands[6])
        self.assertEqual(result.execution.elapsed_ns, 950)
        self.assertTrue(all(call[1] == "/fixtures" for call in calls))
        self.assertTrue(all(call[2] == {"LC_ALL": "C", "SAMPLE": "1"} for call in calls))
        self.assertEqual(result.to_record()["ratios"], {
            "instructions_per_cycle": 2.0, "branch_miss_fraction": 0.1,
        })

    def test_reject_workload_mismatch_and_do_not_replay_bad_baseline(self):
        def mock_capture(argv, *, cwd, env, timeout_s, rss=False):
            if rss:
                return c.Execution(0, b"good", b"", 1000, 60, "linux_wait4_ru_maxrss")
            path = Path(argv[argv.index("-o") + 1])
            path.write_text("4;;cycles:u;123;100.00\n8;;instructions:u;123;100.00\n")
            return c.Execution(0, b"different output", b"", 1000, None, None)
        measured = c.measure(["flux"], groups=c.GROUPS[:1], expected_stdout=b"good",
                             probe=c.PerfProbe("ready", executable="/fake/perf"),
                             capture=mock_capture)
        self.assertEqual(measured.passes[0].status, "workload_mismatch")
        self.assertIsNone(measured.to_record()["ratios"]["instructions_per_cycle"])
        first_bad = c.measure(["flux"], expected_stdout=b"bad", capture=mock_capture)
        self.assertEqual(first_bad.perf.reason, "workload_not_verified")
        self.assertEqual(first_bad.passes, ())

    def test_explicit_tool_failure_beats_same_expected_quiet_error(self):
        def mock_capture(argv, *, cwd, env, timeout_s, rss=False):
            if not rss:
                output = Path(argv[argv.index("-o") + 1])
                output.write_text("Error: No permission to enable cycles:u event.\n")
            return c.Execution(1, b"", b"", 950, None, None)
        result = c.measure(["flux"], groups=c.GROUPS[:1], expected_status=1,
                           probe=c.PerfProbe("ready", executable="/fake/perf"),
                           capture=mock_capture)
        self.assertEqual(result.passes[0].status, "permission_denied")

    def test_real_wait4_rss_and_portable_elapsed_fallback(self):
        argv = [sys.executable, "-c", "import sys; print('42'); print('e', file=sys.stderr)"]
        real = c.run_timed(argv)
        self.assertEqual((real.status, real.stdout, real.stderr), (0, b"42\n", b"e\n"))
        self.assertGreater(real.elapsed_ns, 0)
        if sys.platform.startswith("linux") and hasattr(os, "wait4"):
            self.assertEqual(real.rss_method, "linux_wait4_ru_maxrss")
            self.assertGreater(real.peak_rss_kib, 0)
        with patch.object(c.sys, "platform", "darwin"):
            fallback = c.run_timed(argv)
            self.assertEqual(fallback.status, 0)
            self.assertGreater(fallback.elapsed_ns, 0)
            self.assertIsNone(fallback.peak_rss_kib)
            self.assertIsNone(fallback.rss_method)
            self.assertEqual(c.probe_perf().reason, "not_linux")

    def test_real_timeout_reports_no_rss_sample(self):
        timed = c.run_timed([sys.executable, "-c", "import time; time.sleep(30)"], timeout_s=.05)
        self.assertEqual(timed.status_reason, "timeout")
        self.assertIsNone(timed.peak_rss_kib)
        self.assertLess(timed.elapsed_ns, 5_000_000_000)

    def test_cli_is_optional_and_does_not_need_perf(self):
        cli = Path(c.__file__)
        exe = sys.executable
        report = subprocess.run(
            [exe, "-B", str(cli), "--expected-status", "42", "--",
             exe, "-c", "raise SystemExit(42)"],
            env={**os.environ, "PATH": "/nonexistent-ferrum-path"}, capture_output=True,
            timeout=6, check=True,
        )
        value = json.loads(report.stdout)
        self.assertEqual(value["timing"]["status"], 42)
        if sys.platform.startswith("linux"):
            self.assertEqual(value["perf"]["reason"], "perf_not_found")
        self.assertIsNone(value["ratios"]["instructions_per_cycle"])


if __name__ == "__main__":
    unittest.main()
