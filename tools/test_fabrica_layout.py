"""Use real GNU-toolchain ELF fixtures; no benchmark, Rust rebuild or executable launch."""

import hashlib
import json
from pathlib import Path
import platform
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

import fabrica_layout as layout
from test_fabrica_receipt import matrix


HERE = Path(__file__).resolve().parent
GNU_X86 = sys.platform == "linux" and platform.machine() == "x86_64" and all(
    shutil.which(tool) for tool in ("readelf", "gcc", "strip"))


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


@unittest.skipUnless(GNU_X86, "requires GNU ELF tooling on Linux x86-64")
class LayoutTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def fixture(self, name, *, link=(), output=None):
        source = self.root / "layout.c"
        source.write_text(f"""#include <stdio.h>
__attribute__((noinline,section(".text.hot.fixture")))
int hot(int x) {{ return x + 2; }}
__attribute__((noinline,section(".text.unlikely.fixture")))
int cold(int x) {{ return x - 3; }}
int main(int argc, char **argv) {{
    FILE *out = fopen({json.dumps(str(self.root / "launched"))}, "w");
    if (out) fclose(out);
    return argc > 4 ? cold(argc) : hot(argc);
}}
""")
        binary = output or self.root / name
        subprocess.run(["gcc", "-O2", str(source), *link, "-o", str(binary)], check=True)
        return binary

    def cli(self, *args):
        return subprocess.run([sys.executable, "-B", str(HERE / "fabrica_layout.py"), *map(str, args)],
                              cwd=self.root, text=True, capture_output=True)

    def test_relocatable_text_and_named_layout_are_observations_only(self):
        binary = self.fixture("emit", link=("-Wl,--emit-relocs", "-Wl,--unique=.text.hot.*",
                                             "-Wl,--unique=.text.unlikely.*"))
        result = self.cli("--binary", binary, "--expect-sha256", sha(binary), "--require-structural")
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertTrue(report["structural_pass"])
        self.assertEqual({row["tag"] for row in report["text_layout"]}, {None, "hot", "cold"})
        self.assertTrue(any(row["target"] == ".text" for row in report["text_relocations"]))
        self.assertEqual(report["rewrite"], "not_run")
        self.assertEqual(report["profile"], "not_collected_or_validated")
        self.assertEqual(report["performance"], "unmeasured")
        self.assertFalse(report["release_certified"])
        self.assertFalse((self.root / "launched").exists())

    def test_ordinary_dynamic_relocations_do_not_qualify_and_stripping_is_detected(self):
        binary = self.fixture("plain")
        original = self.cli("--binary", binary, "--expect-sha256", sha(binary), "--require-structural")
        self.assertEqual(original.returncode, 2)
        report = json.loads(original.stdout)
        self.assertTrue(report["checks"]["retained_symbol_table_section"])
        self.assertFalse(report["checks"]["retained_static_text_relocation_sections"])
        self.assertFalse(report["structural_pass"])
        stripped = self.root / "stripped"
        subprocess.run(["strip", "--strip-all", "-o", str(stripped), str(binary)], check=True)
        stripped_report = layout.audit(stripped, sha(stripped))
        self.assertFalse(stripped_report["checks"]["retained_symbol_table_section"])
        self.assertFalse(stripped_report["structural_pass"])

    def test_a_shared_library_is_not_a_linked_executable_candidate(self):
        library = self.fixture("shared.so", link=("-shared", "-Wl,--emit-relocs"))
        report = layout.audit(library, sha(library))
        self.assertFalse(report["checks"]["linked_executable_entry"])
        self.assertFalse(report["structural_pass"])

    def test_wrong_digest_symlink_non_elf_and_output_overwrite_fail_closed(self):
        binary = self.fixture("plain")
        bad_hash = self.cli("--binary", binary, "--expect-sha256", "0" * 64)
        self.assertEqual(bad_hash.returncode, 2)
        self.assertIn("SHA-256 mismatch", bad_hash.stderr)
        self.assertEqual(bad_hash.stdout, "")
        for forged in [self.root / "symlink", self.root / "non-elf"]:
            if forged.name == "symlink":
                forged.symlink_to(binary)
            else:
                forged.write_bytes(b"not an ELF")
            result = self.cli("--binary", forged, "--expect-sha256", sha(forged))
            self.assertEqual(result.returncode, 2)
            self.assertEqual(result.stdout, "")
        output = self.root / "report.json"
        output.write_text("preserve")
        result = self.cli("--binary", binary, "--expect-sha256", sha(binary), "--output", output)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(output.read_text(), "preserve")

    def test_build_report_size_and_status_are_checked_before_bridge_parsing(self):
        large = self.root / "large.json"
        with large.open("wb") as report:
            report.truncate(layout.MAX_REPORT + 1)
        result = self.cli("--report", large)
        self.assertEqual(result.returncode, 2)
        self.assertIn("bounded regular Fabrica report file", result.stderr)
        self.assertEqual(result.stdout, "")
        link = self.root / "link.json"
        link.symlink_to(large)
        result = self.cli("--report", link)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")

    def test_reuses_the_complete_experimental_matrix_bridge(self):
        data = matrix(self.root)
        selected = data["variants"][0]
        binary = self.root / selected["artifact"]
        self.fixture("fixture", link=("-Wl,--emit-relocs",), output=binary)
        selected.update(executable_bytes=binary.stat().st_size, executable_sha256=sha(binary))
        source = self.root / "matrix.json"
        source.write_text(json.dumps(data))
        result = self.cli("--report", source, "--require-structural")
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["build_scope"], "checked-fabrica-experiment")
        self.assertEqual(report["revision"], data["source"]["revision"])
        self.assertEqual(report["input_report_sha256"], sha(source))
        self.assertEqual(report["binary_sha256"], sha(binary))
        data["full_matrix_built"] = False
        source.write_text(json.dumps(data))
        partial = self.cli("--report", source)
        self.assertEqual(partial.returncode, 2)
        self.assertIn("complete Control/A–G", partial.stderr)
        self.assertEqual(partial.stdout, "")


if __name__ == "__main__":
    unittest.main()
