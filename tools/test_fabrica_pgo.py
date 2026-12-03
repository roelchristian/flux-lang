"""Test Fabrica PGO split and custody without requiring a real LLVM build."""

import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import fabrica_pgo as pgo


GOLDEN = b"expected\n"
HASH = hashlib.sha256(GOLDEN).hexdigest()
HOST = "x86_64-unknown-linux-gnu"


def example(root):
    config = {"schema": 1}
    for name, role in zip(("one", "two", "three"), pgo.SPLITS):
        (root / (name + ".flx")).write_text(name, encoding="utf-8")
        config[role] = [{
            "id": name, "family": name, "path": name + ".flx",
            "repetitions": 2 if role == "training" else 1, "stdout_sha256": HASH,
        }]
    manifest = root / "corpus.json"
    return manifest, config


class CorpusTests(unittest.TestCase):
    def test_checked_in_fixture_plan_with_withheld_families(self):
        plan = pgo.corpus_plan(pgo.SOURCE, pgo.CORPUS)
        self.assertEqual([len(plan[split]) for split in pgo.SPLITS], [7, 2, 3])
        self.assertEqual(sum(row["repetitions"] for row in plan["training"]), 22)

    def test_rejects_path_content_aliases_and_insufficient_holdout(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            manifest, fixture = example(root)
            report = lambda: pgo.corpus_plan(root, manifest)
            manifest.write_text(json.dumps(fixture))
            self.assertEqual(len(report()["training"]), 1)
            exact = fixture["held_out"][0]
            exact["family"] = "one"
            manifest.write_text(json.dumps(fixture))
            with self.assertRaisesRegex(pgo.PgoError, "no untrained"):
                report()
            exact["family"] = "three"
            (root / "three.flx").write_bytes((root / "one.flx").read_bytes())
            manifest.write_text(json.dumps(fixture))
            with self.assertRaisesRegex(pgo.PgoError, "overlapping workload"):
                report()
            exact["path"] = "../outside.flx"
            manifest.write_text(json.dumps(fixture))
            with self.assertRaisesRegex(pgo.PgoError, "beneath"):
                report()

    def test_requires_exact_pinned_sysroot_tool_not_path_fallback(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            response = [
                f"cargo version\nrelease: 1.85.0\nhost: {HOST}",
                f"rustc version\nrelease: 1.85.0\nhost: {HOST}\nLLVM version: 19.1.7",
                str(root),
            ]
            with patch.object(pgo, "executable", side_effect=Path), patch.object(
                pgo, "text_command", side_effect=response
            ), self.assertRaisesRegex(pgo.PgoError, "install llvm-tools-preview"):
                pgo.pinned_tools(root, {})
            tool = root / "lib/rustlib" / HOST / "bin/llvm-profdata"
            tool.parent.mkdir(parents=True)
            tool.write_text("fixture")
            tool.chmod(0o755)
            with patch.object(pgo, "executable", side_effect=Path), patch.object(
                pgo, "text_command", side_effect=[*response, "LLVM version 20.1.0"]
            ), self.assertRaisesRegex(pgo.PgoError, "does not match"):
                pgo.pinned_tools(root, {})


class PipelineTests(unittest.TestCase):
    def fixture(self, root, problem=None):
        manifest, fixture = example(root)
        manifest.write_text(json.dumps(fixture))
        output = root / "out"
        plan = {
            "toolchain": {"cargo": "/pinned/cargo", "rustc": "/pinned/rustc", "target": HOST,
                          "llvm_profdata": "/pinned/lib/llvm-profdata", "linker": "/pinned/cc"},
            "cargo_profile": pgo.release_profile("3", "thin", 1), "cpu": "generic",
            "corpus": pgo.corpus_plan(root, manifest), "release_certified": False,
        }
        options = SimpleNamespace(jobs=1, build_timeout=5, workload_timeout=5, offline=True)
        executed = []

        def run(logdir, name, argv, env, cwd, timeout):
            executed.append(name)
            stdout, stderr = logdir / (name + ".out.log"), logdir / (name + ".err.log")
            stdout.write_bytes(b"")
            stderr.write_bytes(b"")
            self.assertEqual(cwd, root)
            if name.startswith("build-"):
                mode = name.split("-", 1)[1]
                self.assertEqual(env["CARGO_PROFILE_RELEASE_LTO"], "thin")
                self.assertEqual(argv[-1], "--offline")
                self.assertTrue(Path(env["CARGO_TARGET_DIR"]).name == mode)
                flags = env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
                self.assertIn("-Ctarget-cpu=generic", flags)
                self.assertTrue(any(f.startswith(f"-Cprofile-{mode}=") for f in flags))
                self.assertNotIn("LLVM_PROFILE_FILE", env)
                binary = Path(env["CARGO_TARGET_DIR"]) / HOST / "release/flux"
                binary.parent.mkdir(parents=True)
                binary.write_text(mode)
                binary.chmod(0o755)
                if mode == "use" and problem == "mismatch":
                    stderr.write_text("warning: example function control flow change detected (hash=99)")
            elif name == "merge":
                self.assertEqual(argv[0], "/pinned/lib/llvm-profdata")
                self.assertEqual(len(argv[4:]), 2)
                self.assertTrue(all("training-one." in part for part in argv[4:]))
                Path(argv[3]).write_bytes(b"" if problem == "empty-merged" else b"profile")
            elif name == "profile-summary":
                self.assertEqual(argv[1:3], ["show", "--counts"])
                stdout.write_text(
                    f"Total functions: 1\nMaximum function count: {0 if problem == 'zero-count' else 2}\n"
                )
            else:
                stdout.write_bytes(b"wrong\n" if problem == "wrong-output" and name.startswith("held_out") else GOLDEN)
                if name.startswith("training"):
                    self.assertIn("/generate/", argv[0])
                    if problem != "no-profile":
                        file = Path(env["LLVM_PROFILE_FILE"].replace("%p", "123").replace("%m", "module"))
                        file.write_bytes(b"" if problem == "empty-raw" else b"run")
                else:
                    self.assertIn("/use/", argv[0])
                    self.assertNotIn("LLVM_PROFILE_FILE", env)
                    if problem == "leak":
                        next((output / "training-raw").iterdir()).write_bytes(b"rewritten")
            return stdout, stderr, 100

        exit_code = pgo.train_and_check(output, root, plan, {}, options, lambda: None, run)
        self.assertEqual(json.loads((output / "report.json").read_text()), plan)
        self.assertFalse(plan["release_certified"])
        return exit_code, executed, plan

    def test_passes_separate_candidate_through_untrained_corpus(self):
        with TemporaryDirectory() as directory:
            code, stages, plan = self.fixture(Path(directory))
            self.assertEqual(code, 0)
            self.assertEqual(stages, ["build-generate", "training-one.1", "training-one.2",
                                     "merge", "profile-summary", "build-use", "tuning-two.1", "held_out-three.1"])
            self.assertEqual(plan["status"], "profiled_candidate_checked")
            self.assertNotEqual(plan["builds"]["generate"]["sha256"], plan["builds"]["use"]["sha256"])
            self.assertEqual(plan["merged_profile"]["counts"]["Maximum function count"], 2)

    def test_profile_or_observation_failures_never_claim_candidate_checked(self):
        check = {
            "no-profile": "no fresh nonempty", "empty-raw": "no fresh nonempty",
            "empty-merged": "did not produce a fresh nonempty", "zero-count": "no positive",
            "mismatch": "mismatched", "wrong-output": "changed stdout", "leak": "changed the training profiles",
        }
        for behavior, diagnostic in check.items():
            with self.subTest(behavior=behavior), TemporaryDirectory() as directory:
                code, _, plan = self.fixture(Path(directory), behavior)
                self.assertEqual(code, 1)
                self.assertEqual(plan["status"], "failed")
                self.assertIn(diagnostic, plan["error"])


if __name__ == "__main__":
    unittest.main()
