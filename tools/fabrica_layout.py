#!/usr/bin/env python3
"""Read a pinned ELF's linked layout and optional BOLT prerequisites, without rewriting it."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory, TemporaryFile

import fabrica_receipt as bridge

MAX_BINARY = 512 * 1024 * 1024
MAX_REPORT = 4 * 1024 * 1024
MAX_SECTIONS = 4096
HEX = r"[0-9a-fA-F]{1,16}"
SECTION = re.compile(
    rf"^\s*\[\s*(\d+)\]\s+(?:(\S+)\s+)?(\S+)\s+"
    rf"({HEX})\s+({HEX})\s+({HEX})\s+({HEX})\s+"
    r"(?:([A-Za-z]+)\s+)?(\d+)\s+(\d+)\s+\d+\s*$"
)
ARCHITECTURES = {
    "Advanced Micro Devices X86-64": "x86_64-unknown-linux-gnu",
    "AArch64": "aarch64-unknown-linux-gnu",
}
TAGS = {".text.hot": "hot", ".text.unlikely": "cold", ".text.cold": "cold",
        ".text.startup": "startup", ".text.exit": "exit"}
RELOCATION_ENTRIES = {"REL": 16, "RELA": 24}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def read_build_report(path):
    folder = path.parent.resolve()
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
    with os.fdopen(os.open(folder / path.name, flags), "rb") as source:
        info = os.fstat(source.fileno())
        require(stat.S_ISREG(info.st_mode) and 0 < info.st_size <= MAX_REPORT,
                "expected a bounded regular Fabrica report file")
        raw = source.read(MAX_REPORT + 1)
        require(len(raw) == info.st_size, "Fabrica report changed size or exceeded its read bound")
    return raw, folder


def snapshot(binary, pinned_hash, target):
    """Use the exact bytes tested, not a mutable original path passed to readelf."""
    require(re.fullmatch(r"[0-9a-f]{64}", pinned_hash), "expected full lowercase executable SHA-256")
    fd = os.open(binary, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as source, target.open("xb") as destination:
        original = os.fstat(source.fileno())
        require(stat.S_ISREG(original.st_mode) and 0 < original.st_size <= MAX_BINARY,
                "expected a non-empty regular executable within the inspection size bound")
        digest = hashlib.sha256()
        size = 0
        for block in iter(lambda: source.read(1024 * 1024), b""):
            size += len(block)
            require(size <= MAX_BINARY, "executable grew beyond the inspection size bound")
            destination.write(block)
            digest.update(block)
    require(size == original.st_size and digest.hexdigest() == pinned_hash,
            "executable SHA-256 mismatch")
    return size


def readelf(binary):
    tool = shutil.which("readelf")
    require(tool, "GNU readelf is required for this static audit")
    env = {**os.environ, "LC_ALL": "C"}
    version = subprocess.run([tool, "--version"], env=env, timeout=5,
                             capture_output=True, text=True, check=True).stdout
    require(version.startswith("GNU readelf "), "this audit requires GNU readelf output")
    with TemporaryFile() as output, TemporaryFile() as diagnostic:
        result = subprocess.run([tool, "--wide", "--file-header", "--section-headers", str(binary)],
                                env=env, timeout=15, stdout=output, stderr=diagnostic)
        require(result.returncode == 0 and not diagnostic.tell() and output.tell() <= MAX_REPORT,
                "readelf refused the artifact or exceeded the accepted report size")
        output.seek(0)
        text = output.read().decode("ascii")
    return version.splitlines()[0], text


def sections(text, size):
    headers = {}

    def header(name):
        values = re.findall(rf"(?m)^\s*{re.escape(name)}:\s*([^\n]+)$", text)
        require(len(values) == 1, f"missing or ambiguous ELF {name} field")
        return values[0].strip()

    for name in ("Class", "Data", "Machine", "Type", "Entry point address", "Number of section headers"):
        headers[name] = header(name)
    count = int(headers["Number of section headers"])
    require(0 < count <= MAX_SECTIONS, "missing or oversized ELF section table")
    result = {}
    for line in text.splitlines():
        if not re.match(r"^\s*\[\s*\d+", line):
            continue
        row = SECTION.fullmatch(line)
        require(row, "unrecognized ELF section row")
        index, name, kind, address, offset, length, entsize, flags, link, info = row.groups()
        address, offset, length, entsize = (int(v, 16) for v in (address, offset, length, entsize))
        index = int(index)
        require(index not in result and 0 <= index < count, "duplicate or out-of-range ELF section")
        if kind not in ("NULL", "NOBITS"):
            require(offset + length <= size, "file-backed section exceeds the pinned artifact")
        result[index] = dict(name=name or "", kind=kind, address=address, size=length,
                             entsize=entsize, flags=flags or "", link=int(link), info=int(info))
    require(len(result) == count, "incomplete ELF section table")
    return headers, result


def observe(text, size, expected_target=None):
    headers, table = sections(text, size)
    target = ARCHITECTURES.get(headers["Machine"])
    fields_ok = (headers["Class"] == "ELF64" and "little endian" in headers["Data"]
                 and target is not None and (expected_target is None or target == expected_target))
    # GNU distinguishes a verified PIE tag from an arbitrary ET_DYN shared library.
    executable = (headers["Type"].startswith("EXEC ")
                  or headers["Type"] == "DYN (Position-Independent Executable file)")
    entry_address = int(headers["Entry point address"], 16)
    code = {index: row for index, row in table.items() if row["kind"] == "PROGBITS"
            and row["size"] > 0 and "X" in row["flags"] and "A" in row["flags"]}
    entry_ok = entry_address > 0 and any(row["address"] <= entry_address < row["address"] + row["size"]
                                        for row in code.values())
    normal_text = {index: row for index, row in code.items()
                   if row["name"] == ".text" or row["name"].startswith(".text.")}
    symtabs = {index for index, row in table.items()
               if row["kind"] == "SYMTAB" and row["size"] >= 48 and row["entsize"] == 24
               and row["size"] % 24 == 0 and table.get(row["link"], {}).get("kind") == "STRTAB"}
    retained = []
    for row in table.values():
        width = RELOCATION_ENTRIES.get(row["kind"])
        if (width and row["size"] >= width and row["size"] % width == 0
                and row["entsize"] == width and row["link"] in symtabs and row["info"] in normal_text):
            retained.append({"section": row["name"], "target": normal_text[row["info"]]["name"],
                             "bytes": row["size"]})

    def tag(name):
        return next((group for prefix, group in TAGS.items()
                     if name == prefix or name.startswith(prefix + ".")), None)

    text_layout = [{"name": row["name"], "address": row["address"], "bytes": row["size"],
                    "tag": tag(row["name"])} for row in normal_text.values()]
    checks = {"supported_elf_target": fields_ok, "linked_executable_entry": executable and entry_ok,
              "text": any(row["name"] == ".text" for row in normal_text.values()),
              "retained_symbol_table_section": bool(symtabs), "retained_static_text_relocation_sections": bool(retained)}
    return {"target": target, "checks": checks, "text_layout": text_layout,
            "text_relocations": retained, "structural_pass": all(checks.values())}


def audit(binary, pinned_hash, receipt=None):
    require(sys.platform == "linux", "ELF layout preflight currently supports Linux hosts only")
    with TemporaryDirectory(prefix="flux-fabrica-layout-") as directory:
        pinned = Path(directory) / "artifact"
        size = snapshot(binary, pinned_hash, pinned)
        tool, text = readelf(pinned)
    return {
        "schema": "flux-fabrica-layout-v1",
        "binary_sha256": pinned_hash,
        "binary_bytes": size,
        "build_scope": "checked-fabrica-experiment" if receipt else "digest-only",
        "revision": receipt["revision"] if receipt else None,
        "input_report_sha256": receipt["source_report_sha256"] if receipt else None,
        "readelf": tool,
        **observe(text, size, receipt["target"] if receipt else None),
        "optional_tools": {name: "discovered" if shutil.which(name) else "unavailable"
                           for name in ("llvm-bolt", "perf2bolt", "perf")},
        "profile": "not_collected_or_validated",
        "rewrite": "not_run",
        "performance": "unmeasured",
        "release_certified": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--report", type=Path, help="complete Fabrica build report")
    source.add_argument("--expect-sha256", help="independently trusted digest for a standalone artifact")
    parser.add_argument("--binary", type=Path, help="standalone artifact or relocated Fabrica artifact")
    parser.add_argument("--variant", help="matrix ID (default control) or PGO use")
    parser.add_argument("--require-structural", action="store_true",
                        help="exit 2 if static prerequisites fail; does not run BOLT")
    parser.add_argument("--output", type=Path, help="write to a fresh file instead of stdout")
    args = parser.parse_args()
    try:
        if args.report:
            require(sys.platform == "linux", "ELF layout preflight currently supports Linux hosts only")
            raw, folder = read_build_report(args.report)
            receipt = bridge.convert_bytes(raw, folder, selected=args.variant, binary=args.binary)
            binary = Path(receipt["artifact"])
            digest = receipt["binary_sha256"]
        else:
            require(args.binary and not args.variant, "standalone audit needs --binary and not --variant")
            receipt, binary, digest = None, args.binary, args.expect_sha256
        report = audit(binary, digest, receipt)
        text = json.dumps(report, sort_keys=True, indent=2) + "\n"
        if args.output:
            with args.output.open("x", encoding="utf-8") as target:
                target.write(text)
        else:
            sys.stdout.write(text)
        return 2 if args.require_structural and not report["structural_pass"] else 0
    except (OSError, ValueError, TypeError, KeyError, RecursionError, subprocess.SubprocessError) as error:
        print(f"Fabrica layout refused: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
