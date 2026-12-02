"""Benign process-policy cases for the Linux quota supervisor."""
from pathlib import Path
import signal
import subprocess
import tempfile
import time
import sys
import unittest

from flux_quota import run_quota


@unittest.skipUnless(sys.platform == "linux", "Linux process limits")
class QuotaTests(unittest.TestCase):
    def run_child(self, source, **overrides):
        limits = dict(wall_seconds=5, cpu_seconds=2, address_bytes=256 * 1024**2, output_bytes=4096)
        return run_quota([sys.executable, "-I", "-c", source], **(limits | overrides))

    def test_normal_child_status_and_inherited_limits(self):
        out = self.run_child(
            "import resource; "
            "assert 0 <= resource.getrlimit(resource.RLIMIT_CPU)[0] <= 2; "
            "assert 0 <= resource.getrlimit(resource.RLIMIT_AS)[1] <= 256 * 1024**2; "
            "assert resource.getrlimit(resource.RLIMIT_CORE) == (0, 0); "
            "print('ok'); raise SystemExit(7)"
        )
        self.assertEqual((out.status, out.stdout, out.stderr, out.stopped), (7, b"ok\n", b"", None))

    def test_output_bound_is_combined_bytes_and_exact_limit_is_allowed(self):
        source = "import os; os.write(1, bytes([206,177])); os.write(2, b'yz')"
        admitted = self.run_child(source, output_bytes=4)
        self.assertEqual((admitted.status, admitted.stdout, admitted.stderr), (0, "α".encode(), b"yz"))
        self.assertIsNone(admitted.stopped)
        capped = self.run_child(source, output_bytes=3)
        self.assertEqual((capped.status, capped.stopped), (125, "combined child output limit exceeded"))
        self.assertEqual(len(capped.stdout) + len(capped.stderr), 3)
        self.assertTrue(admitted.stdout.startswith(capped.stdout))
        self.assertTrue(admitted.stderr.startswith(capped.stderr))

    def test_supervisor_wall_deadline_is_not_a_child_cpu_failure(self):
        out = self.run_child(
            "import time; print('started', flush=True); time.sleep(4)",
            wall_seconds=1,
        )
        self.assertEqual((out.status, out.stopped), (124, "wall deadline exceeded"))
        self.assertEqual(out.stdout, b"started\n")
        self.assertEqual(out.stderr, b"")

    def test_wall_deadline_still_applies_after_pipes_close(self):
        out = self.run_child("import os, time; os.close(1); os.close(2); time.sleep(4)", wall_seconds=1)
        self.assertEqual((out.status, out.stopped), (124, "wall deadline exceeded"))

    def test_supervisor_sigterm_stops_child(self):
        runner = Path(__file__).with_name("flux_quota.py")
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            ready = folder / "ready"
            binary = folder / "benign-child"
            binary.write_text("#!" + sys.executable + "\n"
                              "from pathlib import Path\nimport os, sys, time\n"
                              "Path(sys.argv[1]).write_text(str(os.getpid()))\n"
                              "time.sleep(10)\n")
            binary.chmod(0o700)
            ready.touch()  # The CLI checks for the script path before execution.
            with subprocess.Popen(
                [sys.executable, "-B", str(runner), "--flux", str(binary), "--wall-seconds", "6", str(ready)],
                stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            ) as supervisor:
                deadline = time.monotonic() + 4
                while not (pid := ready.read_text()) and time.monotonic() < deadline:
                    time.sleep(0.01)
                self.assertTrue(pid, "child never started")
                supervisor.terminate()
                _, stderr = supervisor.communicate(timeout=3)
                self.assertEqual(supervisor.returncode, 143)
                self.assertIn(b"interrupted by SIGTERM", stderr)
                self.assertFalse(Path(f"/proc/{pid}").exists(), "child was not reaped")

    def test_child_signal_is_not_invented_as_a_quota_diagnosis(self):
        out = self.run_child("import os, signal; os.kill(os.getpid(), signal.SIGTERM)")
        self.assertEqual(out.status, 128 + signal.SIGTERM)
        self.assertIsNone(out.stopped)


if __name__ == "__main__":
    unittest.main()
