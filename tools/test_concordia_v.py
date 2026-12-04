"""No Rust builds: real probe paths and synthetic artifacts check the receipt gate."""
from hashlib import sha256
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import sys
import subprocess
import unittest
from unittest.mock import patch

import concordia_v
from concordia_v import (
    COUNTS, FEATURES, INPUT_FILES, PLATFORMS, PROBES, REQUIRED_TESTS, RUST, Collector,
    RELEASE_ENV_KEYS, artifact, build_receipt, candidate_inputs, decode_json, environment,
    expected_steps, file_digest, host_arch, identity, pending, platform_directory, probe_id,
    release_command, release_environment, summarize, verify_platform,
    verify_worktree_inputs, write_json,
)

SHA = "ab" * 20
RUST_SHA = concordia_v.RUST_COMMIT
RUN = "123456.1"
INPUTS = {path: sha256(path.encode()).hexdigest() for path in INPUT_FILES}


def synthetic(root, platform):
    base = platform_directory(root, platform, RUN)
    for subdir in ["logs", "audit", "release/ordinary", "release/audit"]:
        (base / subdir).mkdir(parents=True)
    os_name, arch, target = PLATFORMS[platform]
    steps = {name: {"exit": status, "timeout": False} for name, status in expected_steps().items()}
    binaries = {}
    receipt = {
        "schema": 1, "revision": SHA, "run": RUN, "platform": platform, "system": os_name,
        "architecture": arch, "target": target, "kernel": "sample", "rust_toolchain": RUST,
        "rust_commit": RUST_SHA, "collector_sha256": file_digest(Path(concordia_v.__file__)),
        "steps": steps, "binaries": binaries, "measurements": pending(platform),
        "candidate_inputs": INPUTS.copy(),
    }

    def log(name, stream, content):
        path = base / "logs" / f"{name}.{stream}"
        path.write_bytes(content)
        steps[name][f"{stream}_sha256"] = file_digest(path)

    for name in steps:
        log(name, "stdout", b"")
        log(name, "stderr", b"")
    for name in ("git-head", "git-head-final",
                 *(f"{feature}-build-{when}-head"
                   for feature in FEATURES for when in ("pre", "post"))):
        log(name, "stdout", f"{SHA}\n".encode())
    eol = "\r\n" if os_name == "Windows" else "\n"
    rustc_vv = f"rustc {RUST}\ncommit-hash: {RUST_SHA}\nrelease: {RUST}\nhost: {target}"
    cargo_version = f"cargo {RUST} (pinned fixture)"
    rustc_path = (f"C:\\runner\\rustup\\{RUST}\\bin\\rustc.exe" if os_name == "Windows"
                  else f"/runner/rustup/{RUST}/bin/rustc")
    log("rustc", "stdout", (rustc_vv.replace("\n", eol) + eol).encode())
    log("rustup-rustc", "stdout", (rustc_path + eol).encode())
    log("cargo", "stdout", (cargo_version + eol).encode())
    audit = None
    for feature, flags in FEATURES.items():
        binary = base / "release" / feature / ("flux.exe" if os_name == "Windows" else "flux")
        binary.write_bytes(feature.encode())
        sha = file_digest(binary)
        binaries[feature] = {"features": list(flags), "sha256": sha}
        log(f"{feature}-version", "stdout", b"Flux sample\n")
        write_json(base / f"{feature}-build.json", build_receipt(SHA, target, sha, "Flux sample"))
        argv, _ = release_command(target, RUN, feature)
        steps[f"{feature}-build"]["release"] = {"argv": argv, "env": release_environment(rustc_path)}
        # Independently specify the external Ferrum envelope, not the
        # reducer function whose reconstruction this fixture exercises.
        write_json(base / f"{feature}-ferrum-build.json", {
            "schema": "flux-ferrum-build-v1", "binary_sha256": sha, "revision": SHA,
            "cargo_lock_sha256": INPUTS["Cargo.lock"], "rustc_vv": rustc_vv,
            "cargo_version": cargo_version, "target": target, "profile": "release",
            "rustflags": [], "cargo_features": list(flags), "locked": True, "clean": True,
        })
        for optimize in (0, 1):
            separator = "\r\n" if os_name == "Windows" else "\n"
            log(f"{feature}-tests-o{optimize}", "stdout",
                separator.join(f"test example::{name} ... ok" for name in REQUIRED_TESTS).encode())
            for probe in PROBES:
                for backend in ("hir", "vm"):
                    name = probe_id(feature, optimize, probe, backend)
                    steps[name]["source_sha256"] = (
                        INPUTS[probe.source] if probe.source else None
                    )
                    steps[name]["stdin_sha256"] = sha256(probe.stdin).hexdigest()
                    log(name, "stdout", probe.output)
                    if probe.route == "phases":
                        log(name, "stderr", b"parse_ns\t1\neval_ns\t1\nwork_units\t7\n")
                    if probe.route == "profile":
                        log(name, "stderr", b"Resource profile\nwork_units\t7\ninput_bytes\t0\noutput_bytes\t0\n")
                    if feature == "audit":
                        matched = dict.fromkeys(COUNTS, 0)
                        if backend == "vm":
                            matched.update(vm_instructions=1, image_entries=1)
                        else:
                            matched.update(reference_eval_entries=1, hir_eval_entries=1,
                                           hir_root_action_entries=1)
                        uses_vm = int(backend == "vm")
                        paths = {key: value * uses_vm for key, value in probe.vm_paths}
                        paths.update(scalar=uses_vm, root_action_constructed=uses_vm,
                                     root_action_forced=uses_vm)
                        audit = base / "audit" / f"{name}.jsonl"
                        audit.write_text(json.dumps(
                            {"schema": 2, "backend": backend, "route": probe.route,
                             "reference_audit": "strict",
                             "paths": paths, **matched}
                        ) + "\n", encoding="utf-8")
                        steps[name]["sidecar_sha256"] = file_digest(audit)
    write_json(base / "platform.json", receipt)
    return base, receipt, audit


class ConcordiaTests(unittest.TestCase):
    def test_configured_probe_inputs_are_real_tracked_checkout_files(self):
        # Synthetic receipts create whatever paths the collector declares. They
        # cannot catch an orphaned path after a repository fixture migration.
        # Check the actual inputs too, before a manual platform run needs them.
        for relative in INPUT_FILES:
            with self.subTest(path=relative):
                path = concordia_v.ROOT / relative
                self.assertFalse(path.is_symlink(), relative)
                self.assertTrue(path.is_file(), f"missing collector input: {relative}")
                tracked = subprocess.run(
                    ["git", "ls-files", "--error-unmatch", "--", relative],
                    cwd=concordia_v.ROOT, capture_output=True, text=True,
                    check=False, timeout=30,
                )
                self.assertEqual(tracked.returncode, 0, tracked.stderr)

    def test_supported_architecture_normalization_and_exact_inputs(self):
        for alias in ("AMD64", "x86_64"):
            self.assertEqual(host_arch(alias), "x64")
        for alias in ("arm64", "aarch64"):
            self.assertEqual(host_arch(alias), "arm64")
        self.assertEqual(host_arch("i686"), "i686")
        for value, run in [("main", RUN), (SHA.upper(), RUN), (SHA, "01.1"), (SHA, "123")]:
            with self.assertRaises(ValueError):
                identity(value, run)
        identity(SHA, RUN)

    def test_complete_matrix_is_evidence_not_qualification(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            for key in PLATFORMS:
                result, _, _ = synthetic(root, key)
                self.assertEqual(verify_platform(result, key, SHA, RUN, INPUTS), [])
            report = summarize(root, SHA, RUN, "success", INPUTS)
            self.assertTrue(report["correctness_evidence_complete"])
            self.assertFalse(report["cutover_eligible"])
            self.assertEqual(report["release_qualification"], "not_evaluated")
            self.assertEqual(report["functional_closure"], "not_evaluated")
            self.assertEqual(report["platforms"]["macos-arm64"]["measurements"]
                                   ["peak_process_memory"]["status"], "unsupported")
            self.assertFalse(summarize(root, SHA, RUN, "failure", INPUTS)["correctness_evidence_complete"])

    def test_wrong_identity_changed_binary_and_missing_platform_are_distinct(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            linux, _, _ = synthetic(root, "linux-x64")
            windows, win, _ = synthetic(root, "windows-x64")
            win["run"] = "1234.2"
            win["binaries"]["audit"]["features"] = ["some-extension"]
            write_json(windows / "platform.json", win)
            (linux / "release/ordinary/flux").write_bytes(b"other")
            report = summarize(root, SHA, RUN, "success", INPUTS)
            self.assertFalse(report["correctness_evidence_complete"])
            self.assertEqual(report["platforms"]["macos-arm64"]["checks"], "missing")
            self.assertIn("wrong run", report["platforms"]["windows-x64"]["issues"])
            self.assertTrue(any("wrong Cargo features" in error for error in
                                report["platforms"]["windows-x64"]["issues"]))
            self.assertTrue(any("wrong binary digest" in error for error in
                                report["platforms"]["linux-x64"]["issues"]))

    def test_failed_cargo_named_probe_or_wrong_route_cannot_be_hidden(self):
        with TemporaryDirectory() as tmp:
            base, receipt, audit = synthetic(Path(tmp), "macos-arm64")
            receipt["steps"]["audit-tests-o1"]["exit"] = 101
            test_log = base / "logs/ordinary-tests-o0.stdout"
            test_log.write_text("test result: ok. 0 passed; 0 failed\n", encoding="utf-8")
            receipt["steps"]["ordinary-tests-o0"]["stdout_sha256"] = file_digest(test_log)
            write_json(base / "platform.json", receipt)
            row = decode_json(audit.read_bytes())
            row.update(reference_eval_entries=1, hir_fallback_entries=1)
            write_json(audit, row)
            issues = verify_platform(base, "macos-arm64", SHA, RUN, INPUTS)
            for fragment in ("audit-tests-o1: failed", "required test did not pass", "strict audit"):
                self.assertTrue(any(fragment in issue for issue in issues), issues)
            audit.write_text(json.dumps(row) + "\n", encoding="utf-8")
            issues = verify_platform(base, "macos-arm64", SHA, RUN, INPUTS)
            self.assertTrue(any("sidecar SHA-256 mismatch" in issue for issue in issues), issues)
            receipt["steps"][audit.stem]["sidecar_sha256"] = file_digest(audit)
            write_json(base / "platform.json", receipt)
            issues = verify_platform(base, "macos-arm64", SHA, RUN, INPUTS)
            self.assertTrue(any("fallback" in issue for issue in issues), issues)

    def test_old_attempt_artifacts_do_not_fill_the_current_matrix(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            synthetic(root, "linux-x64")
            report = summarize(root, SHA, "123456.2", "success", INPUTS)
            self.assertEqual(report["platforms"]["linux-x64"]["checks"], "missing")
            self.assertFalse(report["correctness_evidence_complete"])


    def test_independent_candidate_blobs_are_not_replaced_by_worktree_bytes(self):
        with TemporaryDirectory() as tmp:
            checkout = Path(tmp)
            def git(*args):
                return subprocess.run(
                    ["git", "-c", "core.autocrlf=false", "-c", "commit.gpgsign=false",
                     "-c", "user.name=Concordia fixture", "-c", "user.email=fixture@example.invalid",
                     *args],
                    cwd=checkout, check=True, capture_output=True,
                ).stdout
            git("init", "--quiet")
            for name in INPUT_FILES:
                path = checkout / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(name.encode())
            git("add", "--", *INPUT_FILES)
            git("commit", "--quiet", "-m", "candidate input fixture")
            candidate = git("rev-parse", "HEAD").decode().strip()
            checked = candidate_inputs(checkout, candidate)
            self.assertEqual(checked, INPUTS)
            verify_worktree_inputs(checkout, checked)
            (checkout / "Cargo.lock").write_bytes(b"modified")
            self.assertEqual(candidate_inputs(checkout, candidate), INPUTS)
            with self.assertRaisesRegex(ValueError, "worktree input differs"):
                verify_worktree_inputs(checkout, checked)
            with self.assertRaisesRegex(ValueError, "checkout root"):
                candidate_inputs(checkout / "benchmarks", candidate)
            with self.assertRaisesRegex(ValueError, "another revision"):
                candidate_inputs(checkout, SHA)

    def test_matching_run_and_audit_cannot_hide_changed_executed_input(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            for key in PLATFORMS:
                synthetic(root, key)
            self.assertFalse(summarize(root, SHA, RUN, "success", None)
                             ["correctness_evidence_complete"])
            base = platform_directory(root, "linux-x64", RUN)
            receipt = decode_json((base / "platform.json").read_bytes())
            receipt["candidate_inputs"]["Cargo.lock"] = "09" * 32
            receipt["steps"]["audit-o0-cli-vm"]["source_sha256"] = None
            receipt["steps"]["ordinary-o1-repl-hir"]["stdin_sha256"] = sha256(b"").hexdigest()
            write_json(base / "platform.json", receipt)
            issues = verify_platform(base, "linux-x64", SHA, RUN, INPUTS)
            self.assertIn("candidate input hashes do not match the pinned Git blobs", issues)
            for test in ("audit-o0-cli-vm", "ordinary-o1-repl-hir"):
                self.assertIn(f"{test}: wrong executed source or stdin digest", issues)

    def test_cargo_overrides_and_ambient_flux_selection_are_not_inherited(self):
        with patch.dict(os.environ, {
            "RUSTC": "other-compiler", "RUSTC_WRAPPER": "wrapper",
            "CARGO_BUILD_RUSTC": "other-compiler", "CARGO_BUILD_TARGET": "other-target",
            "CARGO_TARGET_DIR": "other-target-dir", "CARGO_ENCODED_RUSTFLAGS": "flag",
            "CARGO_BUILD_RUSTFLAGS": "flag", "RUSTC_BOOTSTRAP": "flag",
            "LD_PRELOAD": "untrusted-library", "DYLD_INSERT_LIBRARIES": "untrusted-library",
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS": "flag",
            "CARGO_PROFILE_RELEASE_DEBUG": "2", "FLUX_BACKEND": "vm",
        }):
            cleaned = environment()
            for key in (
                "RUSTC", "RUSTC_WRAPPER", "CARGO_BUILD_RUSTC", "CARGO_BUILD_TARGET",
                "CARGO_TARGET_DIR", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_RUSTFLAGS",
                "LD_PRELOAD", "DYLD_INSERT_LIBRARIES", "RUSTC_BOOTSTRAP",
                "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS",
                "CARGO_PROFILE_RELEASE_DEBUG", "FLUX_BACKEND",
            ):
                self.assertNotIn(key, cleaned)
            self.assertEqual(environment({"RUSTC": "pinned"})["RUSTC"], "pinned")

    def test_collector_keeps_exit_and_raw_streams(self):
        with TemporaryDirectory() as tmp:
            base = Path(tmp)
            collector = Collector(base)
            status, stdout = collector.run("raw", [
                sys.executable, "-c",
                "import sys; sys.stdout.buffer.write(b'out'); sys.stderr.buffer.write(b'error'); sys.exit(3)",
            ])
            self.assertEqual((status, stdout), (3, b"out"))
            self.assertFalse(collector.steps["raw"]["timeout"])
            self.assertEqual((base / "logs/raw.stderr").read_bytes(), b"error")
            self.assertEqual(collector.steps["raw"]["stderr_sha256"], file_digest(base / "logs/raw.stderr"))

    def test_arch_and_agreed_hashes_cannot_hide_distinct_work(self):
        with TemporaryDirectory() as tmp:
            base, receipt, _ = synthetic(Path(tmp), "macos-arm64")
            receipt["architecture"] = "x64"
            receipt["collector_sha256"] = "ab" * 32
            name = "audit-o1-phases-vm"
            log = base / "logs" / f"{name}.stderr"
            log.write_bytes(log.read_bytes().replace(b"work_units\t7", b"work_units\t8"))
            receipt["steps"][name]["stderr_sha256"] = file_digest(log)
            write_json(base / "platform.json", receipt)
            issues = verify_platform(base, "macos-arm64", SHA, RUN, INPUTS)
            self.assertIn("wrong architecture", issues)
            self.assertIn("collector and trusted checker revisions differ", issues)
            self.assertTrue(any("changed logical counters" in issue for issue in issues))

    def test_strict_mixed_counts_are_denied_even_with_recomputed_digest(self):
        for backend, field, value in [("vm", "scalar", 0),
                                      ("hir", "root_action_forced", 1),
                                      ("hir", "scalar", True)]:
            with self.subTest(backend=backend, field=field), TemporaryDirectory() as tmp:
                base, receipt, _ = synthetic(Path(tmp), "linux-x64")
                name = f"audit-o1-phases-{backend}"
                sidecar = base / "audit" / f"{name}.jsonl"
                row = json.loads(sidecar.read_bytes())
                row["paths"][field] = value
                sidecar.write_bytes((json.dumps(row) + "\n").encode())
                receipt["steps"][name]["sidecar_sha256"] = file_digest(sidecar)
                write_json(base / "platform.json", receipt)
                issues = verify_platform(base, "linux-x64", SHA, RUN, INPUTS)
                self.assertTrue(any(name in issue and ("dispatch" in issue or "isolated" in issue)
                                    for issue in issues), issues)

    def test_ferrum_and_mensura_require_the_same_binary_and_exact_metadata(self):
        for field, changed in ({
            "binary_sha256": "0f" * 32, "revision": "0f" * 20,
            "cargo_lock_sha256": "0f" * 32, "rustc_vv": "rustc 1.85.0",
            "cargo_version": "cargo 1.85.0", "target": "different-target",
            "profile": "debug", "clean": 1, "locked": False,
            "rustflags": ["-Copt-level=0"], "cargo_features": [],
        }).items():
            with self.subTest(field=field), TemporaryDirectory() as tmp:
                base, _, _ = synthetic(Path(tmp), "linux-x64")
                ordinary = decode_json((base / "ordinary-ferrum-build.json").read_bytes())
                for feature in FEATURES:
                    ferrum = decode_json((base / f"{feature}-ferrum-build.json").read_bytes())
                    mensura = decode_json((base / f"{feature}-build.json").read_bytes())
                    self.assertEqual(ferrum["binary_sha256"], mensura["sha256"])
                    self.assertEqual(ferrum["cargo_features"], list(FEATURES[feature]))
                self.assertEqual(ordinary["cargo_features"], [])
                path = base / "audit-ferrum-build.json"
                stamp = decode_json(path.read_bytes())
                stamp[field] = changed
                write_json(path, stamp)
                self.assertIn("audit binary: wrong Ferrum-compatible build identity",
                              verify_platform(base, "linux-x64", SHA, RUN, INPUTS))
        with TemporaryDirectory() as tmp:
            base, _, _ = synthetic(Path(tmp), "linux-x64")
            (base / "audit-ferrum-build.json").unlink()
            self.assertTrue(any("audit-ferrum-build.json" in message for message in
                            verify_platform(base, "linux-x64", SHA, RUN, INPUTS)))

    def test_reducer_reconstructs_native_windows_compiler_path_spelling(self):
        for rustc_path in (
                f"C:/runner/rustup/{RUST}/bin/rustc.exe",
                f"C:/runner\\rustup/{RUST}\\bin/rustc.exe",
        ):
            with self.subTest(rustc_path=rustc_path), TemporaryDirectory() as tmp:
                base, receipt, _ = synthetic(Path(tmp), "windows-x64")
                log = base / "logs/rustup-rustc.stdout"
                log.write_bytes((rustc_path + "\r\n").encode())
                receipt["steps"]["rustup-rustc"]["stdout_sha256"] = file_digest(log)
                write_json(base / "platform.json", receipt)
                self.assertEqual(verify_platform(base, "windows-x64", SHA, RUN, INPUTS), [])
                receipt["steps"]["audit-build"]["release"]["env"]["RUSTC"] = (
                    f"D:\\runner\\rustup\\{RUST}\\bin\\rustc.exe"
                )
                write_json(base / "platform.json", receipt)
                self.assertIn("audit binary: Ferrum release invocation or sanitized flags differ",
                              verify_platform(base, "windows-x64", SHA, RUN, INPUTS))

    def test_ferrum_build_requires_actual_release_invocation_and_clean_checks(self):
        with TemporaryDirectory() as tmp:
            base, receipt, _ = synthetic(Path(tmp), "linux-x64")
            invocation = receipt["steps"]["audit-build"]["release"]
            for option in ("--locked", "--release", "--no-default-features", "--features"):
                with self.subTest(option=option):
                    argv = invocation["argv"].copy()
                    invocation["argv"].remove(option)
                    write_json(base / "platform.json", receipt)
                    self.assertTrue(any("Ferrum release invocation" in message for message in
                                    verify_platform(base, "linux-x64", SHA, RUN, INPUTS)))
                    invocation["argv"] = argv
            invocation["env"]["CARGO_ENCODED_RUSTFLAGS"] = None
            write_json(base / "platform.json", receipt)
            self.assertTrue(any("Ferrum release invocation" in message for message in
                            verify_platform(base, "linux-x64", SHA, RUN, INPUTS)))
            invocation["env"]["CARGO_ENCODED_RUSTFLAGS"] = ""
            for name, content, diagnosis in [
                ("audit-build-post-clean", b" M Cargo.lock\n", "Ferrum build checkout was not clean"),
                ("cargo", b"cargo 1.86.0\n", "Ferrum receipt requires the pinned Cargo version"),
                ("rustc", b"rustc 1.86.0\n", "unexpected rustc version header"),
            ]:
                with self.subTest(name=name):
                    path = base / "logs" / f"{name}.stdout"
                    old = path.read_bytes()
                    path.write_bytes(content)
                    # Correcting the transport digest must not hide bad raw evidence.
                    receipt["steps"][name]["stdout_sha256"] = file_digest(path)
                    write_json(base / "platform.json", receipt)
                    self.assertTrue(any(diagnosis in message for message in
                                    verify_platform(base, "linux-x64", SHA, RUN, INPUTS)))
                    path.write_bytes(old)
                    receipt["steps"][name]["stdout_sha256"] = file_digest(path)

    def test_clean_checkout_and_matching_input_blobs_cannot_hide_wrong_build_head(self):
        for when in ("pre", "post"):
            with self.subTest(when=when), TemporaryDirectory() as tmp:
                base, receipt, _ = synthetic(Path(tmp), "linux-x64")
                name = f"audit-build-{when}-head"
                path = base / "logs" / f"{name}.stdout"
                path.write_bytes(b"d" * 40 + b"\n")
                # Keep the other clean/hash evidence and update this log's
                # transport hash: only comparing the actual HEAD can reject it.
                receipt["steps"][name]["stdout_sha256"] = file_digest(path)
                write_json(base / "platform.json", receipt)
                issues = verify_platform(base, "linux-x64", SHA, RUN, INPUTS)
                self.assertIn(f"audit binary: Ferrum build checkout differs from candidate: {name}",
                              issues)

    def test_collector_records_exact_safe_release_fields_from_the_child_environment(self):
        with TemporaryDirectory() as tmp, patch.dict(os.environ, {
            "CARGO_ENCODED_RUSTFLAGS": "ambient", "RUSTC_WRAPPER": "ambient",
            "CONCORDIA_PRIVATE_SENTINEL": "never record this",
        }):
            collector = Collector(Path(tmp))
            command = [sys.executable, "-c",
                       "import os, sys; sys.stdout.buffer.write("
                       "os.environ['CARGO_ENCODED_RUSTFLAGS'].encode() + bytes([10]))"]
            extra = release_environment(Path("/toolchain/bin/rustc"))
            status, output = collector.run("release", command, extra=extra, record_release=True)
            self.assertEqual((status, output), (0, b"\n"))
            release = collector.steps["release"]["release"]
            self.assertEqual(release["env"], extra)
            self.assertEqual(set(release["env"]), set(RELEASE_ENV_KEYS))
            self.assertEqual(release["argv"], command)

    def test_tampered_log_symlink_and_duplicate_json_are_rejected(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            base, _, _ = synthetic(root, "linux-x64")
            path = base / "logs/git-head.stdout"
            path.write_bytes(b"changed")
            self.assertTrue(any("log digest mismatch" in issue
                                for issue in verify_platform(base, "linux-x64", SHA, RUN, INPUTS)))
            with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
                decode_json(b'{"schema": 1, "schema": 2}')
            link = base / "other"
            try:
                link.symlink_to(base / "logs", target_is_directory=True)
            except (OSError, NotImplementedError):
                return
            with self.assertRaisesRegex(ValueError, "unsafe artifact"):
                artifact(base, "other/git-head.stdout")


if __name__ == "__main__":
    unittest.main()
