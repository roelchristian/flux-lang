"""Checks for misleading counts and lost measurement failures in the census."""

from contextlib import redirect_stderr
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import test_census as census


class SourceCensus(unittest.TestCase):
    def test_python_test_filename_requires_authored_tests(self):
        self.assertFalse(census.python_test_source("tools/test_census.py", b"def main(): pass"))
        self.assertTrue(census.python_test_source("tools/test_unit.py", b"class Checks:\n def test_case(self): pass"))
        self.assertTrue(census.python_test_source("benchmarks/routes_test.py", b"def test_case(): pass"))

    def test_test_attributes_are_not_string_or_comment_matches(self):
        source = br'''// #[test] fn invented() {}
            const TEXT: &str = r#"#[test] .output()"#;
            /* #[test] /* .spawn() */ */
            #[cfg(test)] mod tests {
                #[test] fn actual() { Fixture::new("ok").accepts("", ""); }
            }
            fn helper() { cmd.output(); child.spawn(); }
        '''
        count, inline, calls = census.rust_counts(source)
        self.assertEqual(count, 1)
        self.assertTrue(inline)
        self.assertEqual(calls, {"Fixture::new": 1, "accepts": 1, "output": 1, "spawn": 1})

    def test_source_categories_keep_inline_bytes_separate(self):
        result = census.inventory([
            ("tests/language/a.rs", b"#[test] fn x() {}"),
            ("src/runtime/unit_tests.rs", b"#[test] fn y() {}"),
            ("src/runtime/engine.rs", b"fn engine() {} #[cfg(test)] mod tests {}"),
            ("tests/fixtures/data.csv", b"a,b\n"),
            ("tools/test_a.py", b"def test_a(): pass"),
            ("examples/module.flx", b"0"),
            ("examples/manifest.json", b'[{"entry":"a","rerun":{}}]'),
        ])
        self.assertEqual(result["groups"]["src/dedicated"]["files"], 1)
        self.assertEqual(result["groups"]["src/ordinary"]["files"], 1)
        self.assertEqual(result["groups"]["external_fixtures"]["bytes"], 4)
        self.assertEqual(result["examples"], {"source_files": 1, "executable_entries": 1,
                                              "overwrite_rerun_entries": 1})

    def test_revision_is_immutable_while_worktree_can_change(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            subprocess.run(["git", "init", "-q", temp], check=True)
            file = root / "tests" / "a.rs"
            file.parent.mkdir()
            file.write_text("before")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "-c", "user.name=Census", "-c", "user.email=census@example.invalid",
                            "commit", "-qm", "baseline"], cwd=root, check=True)
            file.write_text("after")
            self.assertEqual(list(census.sources(root, "HEAD")), [("tests/a.rs", b"before")])
            self.assertEqual(list(census.sources(root)), [("tests/a.rs", b"after")])
            before = census.repository_provenance(root, "HEAD")
            self.assertTrue(before["working_tree_dirty"])
            self.assertTrue(before["declared_revision_matches_head"])
            file.unlink()
            (root / "tests" / "new.rs").write_text("new")
            self.assertEqual(list(census.sources(root)), [("tests/new.rs", b"new")])
            after = census.repository_provenance(root, "HEAD")
            self.assertEqual(before["git_revision"], after["git_revision"])
            self.assertNotEqual(before["tracked_diff_sha256"], after["tracked_diff_sha256"])
            self.assertNotEqual(before["untracked_source_sha256"], after["untracked_source_sha256"])

    def test_archive_revision_is_explicitly_unverified(self):
        with tempfile.TemporaryDirectory() as temp:
            provenance = census.repository_provenance(Path(temp), "b174e44")
            self.assertEqual(provenance["declared_revision"], "b174e44")
            self.assertIsNone(provenance["git_revision"])
            self.assertIsNone(provenance["declared_revision_matches_head"])
            self.assertIsNone(provenance["working_tree_dirty"])


class Measurements(unittest.TestCase):
    def test_process_tree_snapshot_counts_descendants_and_excludes_other_processes(self):
        with tempfile.TemporaryDirectory() as temp:
            proc = Path(temp)

            def process(pid, parent, rss, start=100):
                directory = proc / str(pid)
                directory.mkdir()
                fields = ["S", str(parent)] + ["0"] * 17 + [str(start)]
                (directory / "stat").write_text(f"{pid} (name with ) parentheses) " + " ".join(fields))
                if rss is not None:
                    (directory / "status").write_text(f"Name:\tfixture\nVmRSS:\t{rss} kB\n")

            process(10, 1, 20)
            process(11, 10, 30)
            process(12, 11, 40)
            process(13, 1, 9000)  # A sibling is not part of the measured command.
            process(14, 10, None)  # Exit between stat and status must not break sampling.
            sample = census.process_tree_snapshot(10, proc)
            self.assertEqual(sample["rss_kib"], 90)
            self.assertEqual(sample["processes"], 4)
            self.assertEqual(sample["unreadable_rss_entries"], 1)
            self.assertFalse(census.process_tree_snapshot(10, proc, root_start_time=99)["root_present"])
            self.assertFalse(census.process_tree_snapshot(999, proc)["root_present"])

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux /proc measurement")
    def test_process_tree_measurement_observes_a_live_allocating_child(self):
        child = "import time; allocation = bytearray(12*1024*1024); print('ready', flush=True); time.sleep(0.4)"
        parent = ("import subprocess, sys, time; allocation = bytearray(8*1024*1024); "
                  f"child = subprocess.Popen([sys.executable, '-c', {child!r}], stdout=subprocess.PIPE); "
                  "child.stdout.readline(); time.sleep(0.3); child.wait()")
        measured, _ = census.measure([sys.executable, "-c", parent], Path.cwd(),
                                     process_tree_memory=True, memory_sample_interval=0.01)
        self.assertEqual(measured["exit_code"], 0)
        sample = measured["process_tree_memory"]
        self.assertIsNone(sample["sampler_error"])
        self.assertGreater(sample["samples_with_root"], 0)
        self.assertGreaterEqual(sample["maximum_observed_processes"], 2)
        self.assertGreater(sample["sampled_max_aggregate_rss_kib"], 20 * 1024)
        self.assertGreater(sample["scan_wall_seconds"], 0)

    def test_sampler_stops_and_reports_failed_discovery(self):
        with patch.object(census, "process_tree_snapshot", side_effect=OSError("missing proc")):
            sampler = census.ProcessTreeMemory(123, 0.01)
            sampler.start()
            sampler.thread.join(timeout=2)
            report = sampler.stop()
        self.assertFalse(sampler.thread.is_alive())
        self.assertIn("missing proc", report["sampler_error"])
        self.assertIsNone(report["sampled_max_aggregate_rss_kib"])

    def test_kernel_trace_filter_requires_tracing_and_linux(self):
        command = ["measure", "--label", "invalid", "--trace-seccomp-bpf", "--", "test-binary"]
        with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as rejected:
            census.main(command)
        self.assertEqual(rejected.exception.code, 2)
        command.insert(3, "--trace-exec")
        with patch.object(census.sys, "platform", "darwin"), redirect_stderr(io.StringIO()), \
                self.assertRaises(SystemExit) as rejected:
            census.main(command)
        self.assertEqual(rejected.exception.code, 2)

    def test_exec_trace_excludes_failed_searches_and_handles_resumed_calls(self):
        trace = '''12 execve("/missing/flux", ["flux"], 0x1) = -1 ENOENT (No such file)
12 execve("/bin/flux", ["flux"], 0x1) = 0
13 execve("/bin/flux", ["flux"], 0x1 <unfinished ...>
14 execve("/bin/helper", ["helper"], 0x1 <unfinished ...>
13 <... execve resumed>) = 0
14 <... execve resumed>) = -1 ENOENT (No such file)
'''
        self.assertEqual(census.successful_execs(trace), {"/bin/flux": 2})

    def test_trace_validity_distinguishes_tracer_errors_from_test_failures(self):
        trace = '12 execve("/bin/flux", ["flux"], 0x1) = 0\n'
        self.assertTrue(census.trace_summary(trace, "test failed: assertion")['trace_valid'])
        self.assertFalse(census.trace_summary("", "strace: ptrace: Operation not permitted")['trace_valid'])
        # A partial trace cannot certify a launch total, even if some calls exist.
        partial = census.trace_summary(trace, "strace: ptrace(PTRACE_SEIZE): Operation not permitted")
        self.assertFalse(partial['trace_valid'])
        self.assertEqual(partial['successful_execve_by_path'], {"/bin/flux": 1})

    @unittest.skipUnless(hasattr(census.os, "wait4"), "Unix process measurement")
    def test_measure_reports_failure_output_and_own_resource_usage(self):
        result, output = census.measure([sys.executable, "-c", "print('diagnostic'); raise SystemExit(7)"],
                                        Path.cwd())
        self.assertEqual(result["exit_code"], 7)
        self.assertEqual(output.strip(), "diagnostic")
        self.assertGreater(result["wall_seconds"], 0)
        self.assertGreater(result["peak_rss_kib"], 0)

    def test_libtest_names_and_failures_survive_into_receipt(self):
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / "receipt.json"
            measured = {"exit_code": 1, "wall_seconds": 0.01}
            with patch.object(census.subprocess, "check_output", return_value="family::case: test\n1 test\n"), \
                    patch.object(census, "measure", return_value=(measured, "failed assertion")) as measure, \
                    redirect_stderr(io.StringIO()):
                status = census.main(["measure", "--label", "warm", "--libtest", "--output", str(output),
                                      "--", "test-binary"])
            self.assertEqual(status, 1)
            self.assertEqual(measure.call_args.args[0], ["test-binary", "family::case", "--exact", "--nocapture"])
            receipt = json.loads(output.read_text())
            self.assertEqual(receipt["measurements"][0]["test"], "family::case")
            self.assertEqual(receipt["measurements"][0]["output"], "failed assertion")

    def test_invalid_trace_fails_even_when_command_exit_is_zero(self):
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / "receipt.json"
            measured = {"exit_code": 0, "wall_seconds": 0.01, "trace_valid": False}
            with patch.object(census, "measure", return_value=(measured, "tracer diagnostic")), \
                    redirect_stderr(io.StringIO()):
                status = census.main(["measure", "--label", "trace", "--trace-exec", "--output", str(output),
                                      "--", "test-binary"])
            self.assertEqual(status, 1)
            self.assertFalse(json.loads(output.read_text())["measurements"][0]["trace_valid"])


if __name__ == "__main__":
    unittest.main()
