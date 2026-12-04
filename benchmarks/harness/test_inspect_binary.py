import contextlib
import copy
import io
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from unittest.mock import patch

from harness import inspect_binary as inspect


GNU_OBJECT = """artifact: file format elf64-x86-64
architecture: i386:x86-64, flags 0x0:
artifact: file format elf64-x86-64

Idx Name          Size     VMA               LMA               File off
 12 .text         00000100 0000000000401000  0000000000401000  00001000
 13 .rodata       00000040 0000000000402000  0000000000402000  00002000
"""
LLVM_OBJECT = """artifact: file format mach-o arm64
architecture: arm64
Sections:
Idx Name          Size     VMA              Type
  0 __text        00000020 0000000100000000 TEXT
  1 __const       00000012 0000000100000020 DATA
"""
SYMBOLS = """flux::tiny t 401000 8
<flux::VM as core::fmt::Debug>::fmt T 401008 10
flux::same_address W 401008 10
flux::unstated t 401020
flux::zero_sized T 401030 0
flux::data R 402000 20
"""


class Fixture(unittest.TestCase):
    def setUp(self):
        self.directory = TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.lock = self.root / "Cargo.lock"
        self.lock.write_bytes(b"bounded lock contents\n")
        self.artifact = self.root / "artifact"
        # A syntactically executable artifact which would visibly fail the
        # test if the inspection code ever ran it.
        self.marker = self.root / "artifact-was-executed"
        self.artifact.write_text(f"#!/bin/sh\ntouch '{self.marker}'\n", encoding="ascii")
        self.artifact.chmod(0o700)
        self.receipt = self.root / "receipt.json"
        self.fields = {
            "schema": "flux-ferrum-build-v1",
            "revision": "ab" * 20,
            "binary_sha256": inspect.sha256(self.artifact.read_bytes()),
            "cargo_lock_sha256": inspect.sha256(self.lock.read_bytes()),
            "profile": "release", "locked": True, "clean": True, "rustflags": [],
            "target": "x86_64-unknown-linux-gnu", "rustc_vv": "rustc 1.85.0\nrelease: 1.85.0",
            "cargo_version": "cargo 1.85.0",
        }
        self.save()
        self.argv = [
            str(self.artifact), "--receipt", str(self.receipt), "--lock", str(self.lock),
            "--expect-revision", self.fields["revision"], "--expect-sha256",
            self.fields["binary_sha256"],
        ]

    def save(self):
        self.receipt.write_text(json.dumps(self.fields), encoding="utf-8")

    def synthetic_report(self, extra=(), *, available=True, perf=False):
        def runner(program, arguments, output_limit=inspect.MAX_TOOL_OUTPUT):
            if arguments == ["--version"]:
                return f"{program} version\n", None
            snapshot = Path(arguments[-1])
            self.assertNotEqual(snapshot, self.artifact)
            self.assertEqual(snapshot.read_bytes(), self.artifact.read_bytes())
            self.assertEqual(snapshot.stat().st_mode & 0o111, 0)
            if "-f" in arguments:
                return GNU_OBJECT, None
            if "-d" in arguments:
                self.assertIn("--start-address=0x401008", arguments)
                self.assertIn("--stop-address=0x401018", arguments)
                return f"{snapshot}: file format elf64-x86-64\n401008: ff  ret\n", None
            self.assertIn("--format=posix", arguments)
            return SYMBOLS, None

        def tools(name):
            return f"/bin/{name}" if available and (name in ("nm", "objdump")
                   or (perf and name == "perf")) else None

        with patch.object(inspect, "run_tool", side_effect=runner), patch.object(
                inspect.shutil, "which", side_effect=tools):
            report = inspect.collect(inspect.arguments([*self.argv, *extra]))
        self.assertFalse(self.marker.exists())
        inspect.validate_report(report)
        return report

    def test_static_report_uses_pinned_nonexecuting_snapshot(self):
        report = self.synthetic_report(("--match", "*flux::*", "--top", "2",
                                       "--disassemble-at", "0x401008"))
        self.assertFalse(report["certified"])
        self.assertEqual(report["artifact"]["binary_sha256"], self.fields["binary_sha256"])
        self.assertEqual(report["object"]["object"]["format"], "elf64-x86-64")
        self.assertEqual(report["symbols"]["text_symbols_unsized"], 2)
        self.assertEqual(report["symbols"]["matching_symbols"], 3)
        self.assertEqual([row["bytes"] for row in report["symbols"]["rows"]], [16, 16])
        disassembly = report["disassembly"]
        self.assertEqual(disassembly["status"], "available")
        self.assertIn("<pinned-artifact>", disassembly["assembly"])
        self.assertEqual(report["sampling"]["status"], "unavailable")
        self.assertIsNone(report["sampling"]["samples"])

    def test_tools_missing_or_perf_exists_but_was_not_run(self):
        report = self.synthetic_report(available=False)
        self.assertEqual(report["object"]["status"], "unavailable")
        self.assertEqual(report["symbols"]["status"], "unavailable")
        self.assertIsNone(report["symbols"]["text_symbols_sized"])
        self.assertEqual(self.synthetic_report(perf=True)["sampling"]["status"], "not_collected")

    def test_required_hashes_and_build_policy_fail_before_any_tool(self):
        for name, invalid in [
            ("revision", "da" * 20), ("binary_sha256", "0" * 64),
            ("cargo_lock_sha256", "0" * 64), ("locked", 1), ("clean", False),
            ("profile", "dev"), ("rustc_vv", "release: 1.99.0"), ("rustflags", [False]),
        ]:
            with self.subTest(name=name), patch.object(inspect, "run_tool") as run:
                original = self.fields[name]
                self.fields[name] = invalid
                self.save()
                with self.assertRaises(ValueError):
                    inspect.collect(inspect.arguments(self.argv))
                self.fields[name] = original
                self.save()
                run.assert_not_called()
        with patch.object(inspect, "run_tool") as run:
            self.artifact.write_bytes(b"mutated executable")
            with self.assertRaisesRegex(ValueError, "artifact bytes"):
                inspect.collect(inspect.arguments(self.argv))
            run.assert_not_called()

    def test_duplicate_json_keys_and_non_json_constants_are_rejected(self):
        cases = [
            '{"schema":"flux-ferrum-build-v1","schema":"other"}',
            '{"unrelated": NaN}',
        ]
        for source in cases:
            with self.subTest(source=source):
                self.receipt.write_text(source, encoding="utf-8")
                with self.assertRaises(ValueError):
                    inspect.collect(inspect.arguments(self.argv))

    def test_missing_symbols_or_out_of_range_disassembly_are_not_invented(self):
        with self.assertRaisesRegex(ValueError, "does not match"):
            self.synthetic_report(("--disassemble-at", "0x402000"))
        with patch.object(inspect, "run_tool", return_value=("noise\n", None)):
            tool = {"status": "available", "path": "/tool", "reason": None}
            symbols, rows = inspect.symbol_report(tool, self.artifact, ["*"], 5)
            self.assertEqual(symbols["status"], "unavailable")
            self.assertIsNone(symbols["text_symbols_sized"])
            self.assertEqual(rows, [])
        with self.assertRaisesRegex(ValueError, "text section"):
            inspect.disassemble({"path": "/tool"}, self.artifact,
                                {"status": "available", "object": inspect.parse_object(GNU_OBJECT)},
                                [{"address": 0x402000, "bytes": 1, "kind": "T", "name": "not-code"}],
                                0x402000)

    def test_static_schema_refuses_fake_samples_and_certification(self):
        report = self.synthetic_report()
        corruptions = [
            lambda r: r.update(certified=True),
            lambda r: r.update(mode="throughput"),
            lambda r: r.update(elapsed_ns=13),
            lambda r: r["sampling"].update(samples=0),
            lambda r: r["sampling"].update(cycles=270),
            lambda r: r["symbols"].update(matching_symbols=False),
            lambda r: r["symbols"]["rows"][0].update(bytes=0),
            lambda r: r["symbols"]["rows"].reverse(),
            lambda r: r["symbols"].update(status="unavailable", reason="no nm"),
            lambda r: r["artifact"].update(binary_sha256="123"),
        ]
        for corrupt in corruptions:
            tampered = copy.deepcopy(report)
            corrupt(tampered)
            with self.assertRaises(ValueError):
                inspect.validate_report(tampered)

    def test_cli_schema_check_does_not_recertify_or_overwrite(self):
        target = self.root / "report.json"
        target.write_text(json.dumps(self.synthetic_report()), encoding="utf-8")
        stdout = io.StringIO()
        with contextlib.redirect_stdout(stdout):
            self.assertEqual(inspect.main(["--check-report", str(target)]), 0)
        self.assertIn("not throughput or provenance recertification", stdout.getvalue())
        invalid = self.root / "invalid.json"
        invalid.write_text('{"schema":"wrong"}', encoding="utf-8")
        result = subprocess.run(
            [sys.executable, "-B", str(Path(inspect.__file__)), "--check-report", str(invalid)],
            capture_output=True, text=True, timeout=5,
        )
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertIn("noncertifying", result.stderr)
        previous = target.read_bytes()
        with patch.object(inspect, "collect", return_value=self.synthetic_report()), (
                contextlib.redirect_stderr(io.StringIO())):
            self.assertEqual(inspect.main([*self.argv, "--output", str(target)]), 2)
        self.assertEqual(target.read_bytes(), previous)
        self.assertFalse(self.marker.exists())


class ToolFormatTests(unittest.TestCase):
    def test_gnu_llvm_sections_and_demangled_symbol_names(self):
        obj = inspect.parse_object(LLVM_OBJECT)
        self.assertEqual(obj["format"], "mach-o arm64")
        self.assertEqual(obj["architecture"], "arm64")
        self.assertEqual(obj["sections"][0]["address"], 0x100000000)
        rows, unsized = inspect.parse_symbols(SYMBOLS)
        self.assertEqual((len(rows), unsized), (3, 2))
        self.assertEqual(rows[0]["name"], "<flux::VM as core::fmt::Debug>::fmt")
        with self.assertRaises(ValueError):
            inspect.parse_object(LLVM_OBJECT + GNU_OBJECT)
        with self.assertRaises(ValueError):
            inspect.parse_symbols("nm: no symbols")

    def test_loader_injection_is_not_passed_to_the_tool(self):
        def fake_run(argv, **kwargs):
            self.assertEqual(argv, ["/tool", "--version"])
            self.assertEqual(kwargs["env"]["LC_ALL"], "C")
            self.assertNotIn("LD_PRELOAD", kwargs["env"])
            self.assertNotIn("DYLD_INSERT_LIBRARIES", kwargs["env"])
            kwargs["stdout"].write(b"fixture tool\n")
            return subprocess.CompletedProcess(argv, 0)

        with patch.dict(inspect.os.environ, {"LD_PRELOAD": "/not-a-library",
                                             "DYLD_INSERT_LIBRARIES": "/nor-this"}), patch.object(
                                                 inspect.subprocess, "run", side_effect=fake_run):
            self.assertEqual(inspect.run_tool("/tool", ["--version"]), ("fixture tool\n", None))


if __name__ == "__main__":
    unittest.main()
