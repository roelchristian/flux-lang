"""Test report custody, completeness and portable/experimental gating."""

import copy
import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import fabrica_receipt as bridge


HOST = "x86_64-unknown-linux-gnu"
CARGO = "cargo 1.85.0 (test)\nrelease: 1.85.0\nhost: " + HOST
RUST = "rustc 1.85.0 (test)\nrelease: 1.85.0\nhost: " + HOST + "\nLLVM version: 19.1.7"
SOURCE = {"revision": "1" * 40, "cargo_lock_sha256": "2" * 64, "lock_sha256": "2" * 64}
COMMAND = ["/rust/cargo", "build", "--locked", "--release", "--bin", "flux", "--target", HOST]


def settings(name="c"):
    opt, lto, count = bridge.MATRIX[name]
    return {"OPT_LEVEL": opt, "LTO": lto, "CODEGEN_UNITS": count, "DEBUG": "0", "STRIP": "none",
            "PANIC": "unwind", "INCREMENTAL": "false", "DEBUG_ASSERTIONS": "false",
            "OVERFLOW_CHECKS": "false"}


def file_record(root, label, data):
    path = root / label
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    path.chmod(0o755)
    return {"artifact": label, "sha256": hashlib.sha256(data).hexdigest(), "bytes": len(data)}


def matrix(root):
    rows = []
    for name in bridge.MATRIX:
        file = file_record(root, f"{name}/target/{HOST}/release/flux", name.encode())
        profile = settings(name)
        rows.append({"id": name, "artifact": file["artifact"], "executable_sha256": file["sha256"],
                     "executable_bytes": file["bytes"], "status": "built", "argv": COMMAND,
                     "cargo_profile": "release", "profile": profile, "measurements": {"exit_code": 0},
                     "environment": {"CARGO_ENCODED_RUSTFLAGS": "-Ctarget-cpu=generic",
                                     **{f"CARGO_PROFILE_RELEASE_{k}": v for k, v in profile.items()}}})
    return {"schema": 1, "tool": "fabrica", "series": "0.94.01", "status": "built", "source": SOURCE,
            "full_matrix_built": True, "release_certified": False, "variants": rows,
            "target": {"triple": HOST, "cpu_policy": "portable", "portable_cpu_policy": True,
                       "rustflags": ["-Ctarget-cpu=generic"], "linker": "/usr/bin/cc"},
            "compiler": {"cargo_version": CARGO, "rustc_version": RUST, "llvm_version": "19.1.7"}}


def pgo(root):
    merged = file_record(root, "merged.profdata", b"llvm")
    raw = file_record(root, "raw/training.profraw", b"training")
    generate = file_record(root, "generate/flux", b"instrumented")
    use = file_record(root, "use/flux", b"profiled")
    generate["argv"] = use["argv"] = COMMAND
    use["rustflags"] = ["-Ctarget-cpu=generic", f"-Cprofile-use={root / merged['artifact']}",
                        "-Cllvm-args=-pgo-warn-missing-function"]
    corpus = {"manifest_sha256": "3" * 64}
    records = []
    for split in bridge.SPLITS:
        golden = {"id": split, "stdout_sha256": hashlib.sha256(split.encode()).hexdigest()}
        corpus[split] = [{**golden, "repetitions": 1}]
        records.append({**golden, "split": split})
    records[0]["raw_profiles"] = [{"path": raw["artifact"], "sha256": raw["sha256"], "bytes": raw["bytes"]}]
    return {
        "schema": 1, "series": "0.94.02", "status": "profiled_candidate_checked",
        "source": SOURCE, "cpu": "generic", "portable_cpu_policy": True, "release_certified": False,
        "toolchain": {"cargo_version": CARGO, "rustc_version": RUST, "llvm": "19.1.7", "target": HOST,
                      "linker": "/usr/bin/cc"},
        "cargo_profile": settings(), "builds": {"generate": generate, "use": use},
        "corpus": corpus, "observations": records,
        "merged_profile": {"path": merged["artifact"], "sha256": merged["sha256"],
                           "bytes": merged["bytes"], "counts": {"Total functions": 2, "Maximum function count": 5}},
    }


class ReceiptTests(unittest.TestCase):
    def check(self, root, report, **options):
        path = root / "report.json"
        path.write_text(json.dumps(report), encoding="utf-8")
        return bridge.convert(path, **options)

    def test_matrix_retains_exact_observation_only_fields(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            receipt = self.check(root, matrix(root), selected="d")
            self.assertEqual(receipt["cargo_profile"], "release")
            self.assertEqual(receipt["profile"], "fabrica-experimental")
            self.assertEqual(receipt["profile_settings"], settings("d"))
            self.assertEqual(receipt["cargo_version"], CARGO.splitlines()[0])
            self.assertEqual(receipt["cargo_vv"], CARGO)
            self.assertEqual(receipt["rustc_vv"], RUST)
            self.assertEqual(receipt["llvm_version"], "19.1.7")
            self.assertEqual(receipt["binary_sha256"], hashlib.sha256(b"d").hexdigest())
            self.assertTrue(receipt["locked"] and receipt["clean"])
            self.assertFalse(receipt["release_certified"])

    def test_native_cannot_masquerade_as_portable(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            report = matrix(root)
            report["target"].update(cpu_policy="native", rustflags=["-Ctarget-cpu=native"], portable_cpu_policy=False)
            for row in report["variants"]:
                row["environment"]["CARGO_ENCODED_RUSTFLAGS"] = "-Ctarget-cpu=native"
            with self.assertRaisesRegex(bridge.ReceiptError, "cannot be imported as portable"):
                self.check(root, report)
            receipt = self.check(root, report, allow_host_specific=True)
            self.assertFalse(receipt["portable_cpu_policy"])
            report["target"]["portable_cpu_policy"] = True
            with self.assertRaisesRegex(bridge.ReceiptError, "CPU policy conflicts"):
                self.check(root, report, allow_host_specific=True)

    def test_partial_stale_or_certification_request_are_refused(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            report = matrix(root)
            partial = copy.deepcopy(report)
            partial["full_matrix_built"] = False
            with self.assertRaisesRegex(bridge.ReceiptError, "complete Control/A–G"):
                self.check(root, partial)
            partial = copy.deepcopy(report)
            partial["variants"].pop()
            with self.assertRaisesRegex(bridge.ReceiptError, "missing variants"):
                self.check(root, partial)
            with self.assertRaisesRegex(bridge.ReceiptError, "cannot certify"):
                self.check(root, report, require_certified=True)
            selected = report["variants"][0]
            (root / selected["artifact"]).write_bytes(b"corrupt")
            with self.assertRaisesRegex(bridge.ReceiptError, "artifact hash mismatch"):
                self.check(root, report)

    def test_pgo_receipt_binds_verified_profile_and_all_roles(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            report = pgo(root)
            receipt = self.check(root, report)
            self.assertEqual(receipt["variant"], "use")
            self.assertEqual(receipt["pgo_profile_sha256"], report["merged_profile"]["sha256"])
            self.assertEqual(receipt["pgo_corpus_sha256"], "3" * 64)
            incomplete = copy.deepcopy(report)
            incomplete["observations"].pop()
            with self.assertRaisesRegex(bridge.ReceiptError, "do not cover"):
                self.check(root, incomplete)
            (root / report["merged_profile"]["path"]).write_bytes(b"fake")
            with self.assertRaisesRegex(bridge.ReceiptError, "artifact hash mismatch"):
                self.check(root, report)


if __name__ == "__main__":
    unittest.main()
