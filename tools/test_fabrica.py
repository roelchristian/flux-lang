"""Fabrica's offline, low-cost driver regression tests (not performance data)."""

from pathlib import Path
import json
import subprocess
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import fabrica


class MatrixTests(unittest.TestCase):
    def test_exact_variants_and_fresh_target_paths(self):
        expected = [
            ("control", "3", "false", 16), ("a", "3", "false", 1),
            ("b", "3", "thin", 16), ("c", "3", "thin", 1),
            ("d", "3", "fat", 1), ("e", "2", "thin", 1),
            ("f", "s", "thin", 1), ("g", "3", "fat", 4),
        ]
        compiler = {"cargo": "/toolchain/cargo", "rustc": "/toolchain/rustc"}
        target = {
            "triple": "x86_64-unknown-linux-gnu",
            "rustflags": ["-Ctarget-cpu=generic"],
            "linker": "/pinned/cc",
        }
        with TemporaryDirectory() as directory:
            output = Path(directory) / "out"
            rows = fabrica.variants(output, compiler, target, fabrica.MATRIX, 2, True)
            self.assertFalse(output.exists())
            self.assertEqual(
                [(row["id"], row["profile"]["OPT_LEVEL"], row["profile"]["LTO"],
                  int(row["profile"]["CODEGEN_UNITS"])) for row in rows], expected,
            )
            self.assertEqual(len({row["environment"]["CARGO_TARGET_DIR"] for row in rows}), 8)
            for row in rows:
                self.assertEqual(row["argv"][-3:], ["--jobs", "2", "--offline"])
                flags = row["environment"]
                self.assertEqual(flags["CARGO_PROFILE_RELEASE_INCREMENTAL"], "false")
                self.assertEqual(flags["CARGO_PROFILE_RELEASE_PANIC"], "unwind")
                self.assertEqual(flags["CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER"], "/pinned/cc")
                self.assertEqual(flags["CARGO_ENCODED_RUSTFLAGS"], "-Ctarget-cpu=generic")
                self.assertTrue(row["artifact"].startswith(row["id"] + "/target/"))

    def test_cpu_guards_and_features(self):
        host = "x86_64-unknown-linux-gnu"
        arm = "aarch64-unknown-linux-gnu"
        env = {}

        def query(args, **_env):
            if "target-list" in args:
                return f"{host}\n{arm}"
            if "cfg" in args:
                return 'target_feature="sse2"\ntarget_arch="x86_64"'
            if "target-libdir" in args:
                return "/does/not/exist"
            return "GNU cc pinned"

        with patch.object(fabrica, "command", side_effect=query), patch.object(
            fabrica, "bin_path", side_effect=Path
        ), patch.object(fabrica, "sha256", return_value="test hash"):
            compiler = {"host": host, "rustc": "rustc"}
            for mode in fabrica.CPU_MODES:
                approved = fabrica.target_config(SimpleNamespace(target=host, cpu=mode, linker=None), compiler, env)
                self.assertEqual(approved["portable_cpu_policy"], mode == "portable")
                self.assertEqual(approved["target_features"], ["sse2"])
            with self.assertRaisesRegex(fabrica.FabricaError, "native CPU tuning"):
                fabrica.target_config(SimpleNamespace(target=arm, cpu="native", linker="cc"), compiler, env)
            with self.assertRaisesRegex(fabrica.FabricaError, "requires an x86-64"):
                fabrica.target_config(SimpleNamespace(target=arm, cpu="x86-64-v3", linker="cc"), compiler, env)
            with self.assertRaisesRegex(fabrica.FabricaError, "explicit --linker"):
                fabrica.target_config(SimpleNamespace(target=arm, cpu="portable", linker=None), compiler, env)

    def test_disallows_toolchain_version_mismatch(self):
        with patch.object(fabrica, "bin_path", side_effect=Path), patch.object(
            fabrica, "command",
            side_effect=[
                "cargo version\nrelease: 1.85.0\nhost: x86",
                "rustc version\nrelease: 1.85.1\nhost: x86\nLLVM version: 19.1.7",
            ],
        ), self.assertRaisesRegex(fabrica.FabricaError, "requires matched"):
            fabrica.toolchain(Path("/pinned"), {})

    def test_config_profiles_and_dirty_checkout_are_refused(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "source"
            source.mkdir()
            subprocess.run(["git", "init", "-q", source], check=True)
            (source / "Cargo.lock").write_text("version = 4\n")
            (source / "Cargo.toml").write_text("[package]\nname = 'fixture'\n")
            subprocess.run(["git", "-C", source, "add", "."], check=True)
            subprocess.run(["git", "-C", source, "-c", "user.name=Test", "-c",
                            "user.email=test@example.com", "commit", "-qm", "fixture"], check=True)
            self.assertEqual(len(fabrica.clean_source(source)["revision"]), 40)
            (source / "Cargo.lock").write_text("modified\n")
            with self.assertRaisesRegex(fabrica.FabricaError, "dirty"):
                fabrica.clean_source(source)
            home = root / "cargo"
            home.mkdir()
            config = home / "config.toml"
            config.write_text("[net]\noffline = true\n")
            self.assertEqual(fabrica.cargo_configs(source, home)[str(config)], fabrica.sha256(config))
            config.write_text("[profile.release]\nopt-level = 1\n")
            with self.assertRaisesRegex(fabrica.FabricaError, "uncontrolled Cargo config"):
                fabrica.cargo_configs(source, home)


class ArtifactTests(unittest.TestCase):
    def run_fixture(self, root, *, outcome, keys=("control",), changed=False):
        output = root / "out"
        compiler = {"cargo": sys.executable, "rustc": "/path/rustc"}
        target = {"triple": "x86_64-unknown-linux-gnu", "linker": "/path/cc", "rustflags": []}
        rows = fabrica.variants(output, compiler, target, keys, 1, True)
        report = {"status": "planned", "full_matrix_built": False, "release_certified": False,
                  "variants": rows}
        for row in rows:
            # The fake Cargo is an actual child with the isolated variant environment.
            code = """
import os, pathlib, sys
print(os.environ["CARGO_PROFILE_RELEASE_LTO"])
print("fixture stderr", file=sys.stderr)
if sys.argv[1] == "fail":
    sys.exit(27)
if sys.argv[1] == "build":
    artifact = pathlib.Path(os.environ["CARGO_TARGET_DIR"]) / "x86_64-unknown-linux-gnu/release/flux"
    artifact.parent.mkdir(parents=True)
    artifact.write_bytes(b"test binary")
    artifact.chmod(0o755)
"""
            row["argv"] = [sys.executable, "-c", code, outcome]
        source_checks = 0

        def check():
            nonlocal source_checks
            source_checks += 1
            if changed and source_checks > 1:
                raise fabrica.FabricaError("source changed")

        status = fabrica.execute(root, output, report, {}, check)
        self.assertEqual(report, json.loads((output / "report.json").read_text()))
        self.assertFalse(report["release_certified"])
        return status, output, report

    def test_full_fake_build_and_measured_records(self):
        with TemporaryDirectory() as directory:
            status, output, report = self.run_fixture(Path(directory), outcome="build", keys=fabrica.MATRIX)
            self.assertEqual(status, 0)
            self.assertTrue(report["full_matrix_built"])
            for row in report["variants"]:
                self.assertEqual(row["status"], "built")
                self.assertEqual(row["executable_bytes"], 11)
                self.assertEqual(row["executable_sha256"], fabrica.sha256(output / row["artifact"]))
                self.assertGreater(row["measurements"]["wall_ns"], 0)
                self.assertIn(row["measurements"]["peak_rss_method"],
                              (None, "linux_wait4_maxrss_largest_reaped_process"))
                self.assertEqual((output / row["stdout_log"]).read_text().strip(), row["profile"]["LTO"])
                self.assertIn("fixture stderr", (output / row["stderr_log"]).read_text())
            with self.assertRaisesRegex(fabrica.FabricaError, "must not already exist"):
                fabrica.check_output(Path(directory), output)

    def test_failures_never_advertise_an_artifact_or_resume_matrix(self):
        for outcome, changed, expected in [
            ("fail", False, "Cargo failed"),
            ("missing", False, "did not produce"),
            ("build", True, "source changed"),
        ]:
            with self.subTest(outcome=outcome), TemporaryDirectory() as directory:
                status, output, report = self.run_fixture(
                    Path(directory), keys=("control", "a"), outcome=outcome, changed=changed,
                )
                self.assertEqual(status, 1)
                self.assertEqual(report["status"], "failed")
                self.assertFalse(report["full_matrix_built"])
                failed, pending = report["variants"]
                self.assertIn(expected, failed["error"])
                self.assertNotIn("executable_sha256", failed)
                self.assertEqual(pending["status"], "planned")
                self.assertFalse((output / "a").exists())


if __name__ == "__main__":
    unittest.main()
