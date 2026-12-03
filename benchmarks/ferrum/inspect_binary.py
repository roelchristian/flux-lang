#!/usr/bin/env python3
"""Inspect pinned release-artifact symbols and sections without executing it."""

import argparse
from fnmatch import fnmatchcase
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory, TemporaryFile

SCHEMA = "flux-ferrum-static-inspection-v1"
HASH = re.compile(r"[0-9a-f]{64}\Z")
REVISION = re.compile(r"[0-9a-f]{40}\Z")
HEX = r"[0-9A-Fa-f]{1,16}"
SYMBOL = re.compile(rf"^(.+?)\s+([A-Za-z?])\s+({HEX})(?:\s+({HEX}))?\s*$")
SECTION = re.compile(rf"^\s*\d+\s+(\S+)\s+({HEX})\s+({HEX})(?:\s|$)")
TEXT_TYPES = frozenset("TtWwIi")
TEXT_SECTIONS = frozenset((".text", "__text"))
MAX_ARTIFACT = 512 * 1024 * 1024
MAX_TOOL_OUTPUT = 24 * 1024 * 1024
MAX_DISASSEMBLY_BYTES = 16 * 1024
MAX_ASSEMBLY_OUTPUT = 256 * 1024
MAX_REPORT = 2 * 1024 * 1024
MAX_RECEIPT = 32 * 1024


def require(condition, message):
    if not condition:
        raise ValueError(message)


def text(value):
    return isinstance(value, str) and bool(value.strip())


def uint(value, *, positive=False):
    return type(value) is int and int(positive) <= value < 1 << 64


def hex_id(pattern, value):
    return isinstance(value, str) and pattern.fullmatch(value) is not None


def strict_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate JSON key: {key}")
        result[key] = value
    return result


def load_json(path, limit):
    with path.open("rb") as stream:
        raw = stream.read(limit + 1)
    require(len(raw) <= limit, "input JSON exceeds bounded size")
    def reject_constant(value):
        raise ValueError(f"non-JSON numeric constant: {value}")
    try:
        data = json.loads(raw.decode("utf-8"), object_pairs_hook=strict_object,
                          parse_constant=reject_constant)
    except RecursionError as error:
        raise ValueError("input JSON has excessive nesting") from error
    return raw, data


def sha256(raw):
    return hashlib.sha256(raw).hexdigest()


def hash_stream(stream, limit, copy=None):
    hasher = hashlib.sha256()
    size = 0
    for block in iter(lambda: stream.read(1024 * 1024), b""):
        size += len(block)
        require(size <= limit, "pinned input exceeds bounded size")
        hasher.update(block)
        if copy is not None:
            copy.write(block)
    return hasher.hexdigest(), size


def build_receipt(path, expected_revision, expected_sha256, lock):
    require(hex_id(REVISION, expected_revision), "expected full lowercase git revision")
    require(hex_id(HASH, expected_sha256), "expected full lowercase artifact SHA-256")
    raw, receipt = load_json(path, MAX_RECEIPT)
    require(isinstance(receipt, dict) and receipt.get("schema") == "flux-ferrum-build-v1",
            "expected flux-ferrum-build-v1 release receipt")
    require(receipt.get("revision") == expected_revision, "release receipt revision mismatch")
    require(receipt.get("binary_sha256") == expected_sha256, "release receipt artifact hash mismatch")
    require(receipt.get("profile") == "release" and receipt.get("locked") is True
            and receipt.get("clean") is True, "receipt must attest a clean, locked release build")
    for key in ("target", "rustc_vv", "cargo_version"):
        require(text(receipt.get(key)), f"release receipt needs {key}")
    require(re.search(r"(?m)^release: 1\.85\.0$", receipt["rustc_vv"]),
            "release receipt must attest the repository's Rust 1.85.0")
    require(isinstance(receipt.get("rustflags"), list)
            and all(isinstance(arg, str) for arg in receipt["rustflags"]),
            "release receipt needs rustflags string array")
    require(lock.is_file(), "Cargo.lock input must be a regular file")
    with lock.open("rb") as stream:
        lock_sha, _ = hash_stream(stream, 1024 * 1024)
    require(receipt.get("cargo_lock_sha256") == lock_sha, "release receipt Cargo.lock digest mismatch")
    return {
        "revision": expected_revision,
        "binary_sha256": expected_sha256,
        "cargo_lock_sha256": lock_sha,
        "receipt_sha256": sha256(raw),
        **{key: receipt[key] for key in ("target", "rustc_vv", "cargo_version", "rustflags")},
        "profile": "release",
        "provenance": "pinned-bytes-match-build-attestation",
    }


def take(stream, bound):
    stream.seek(0)
    raw = stream.read(bound + 1)
    require(len(raw) <= bound, "inspection tool output exceeded limit")
    return raw.decode("utf-8", errors="replace")


def run_tool(program, arguments, output_limit=MAX_TOOL_OUTPUT):
    """Never use shell syntax or run the artifact; tool output uses files, not RAM pipes."""
    try:
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(("LD_", "DYLD_"))}
        env["LC_ALL"] = "C"
        with TemporaryFile() as stdout, TemporaryFile() as stderr:
            result = subprocess.run(
                [program, *arguments], stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr,
                timeout=20, env=env, check=False)
            if result.returncode:
                diagnostic = take(stderr, 1024).strip()
                return None, f"tool exited {result.returncode}" + (f": {diagnostic}" if diagnostic else "")
            return take(stdout, output_limit), None
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        return None, str(error)


def inspect_tool(name):
    program = shutil.which(name) or shutil.which(f"llvm-{name}")
    if program is None:
        return {"status": "unavailable", "path": None, "version": None,
                "reason": f"{name} (GNU or LLVM) not found"}
    version, failure = run_tool(program, ["--version"], 4096)
    if not text(version):
        return {"status": "unavailable", "path": program, "version": None,
                "reason": failure or "tool did not identify itself"}
    return {"status": "available", "path": program, "version": version.splitlines()[0],
            "reason": None}


def parse_object(output):
    formats = [tag.strip() for tag in re.findall(r"(?m)\bfile format[ \t]+([^\r\n]+)$", output)]
    architectures = re.findall(r"(?m)^\s*architecture:\s*([^,\n]+)", output)
    require(len(set(formats)) == 1 and text(formats[0]), "no unambiguous object format in objdump report")
    require(len(set(architectures)) <= 1, "mixed object architectures are unsupported")
    sections = [{"name": name, "bytes": int(size, 16), "address": int(address, 16)}
                for line in output.splitlines() if (m := SECTION.match(line))
                for name, size, address in [m.groups()]]
    require(sections, "no parseable object section headers")
    return {"format": formats[0], "architecture": (architectures[0].strip() or None) if architectures else None,
            "sections": sections}


def symbol_order(row):
    return -row["bytes"], row["address"], row["name"], row["kind"]


def parse_symbols(output):
    """Read actual POSIX nm symbol sizes; do not infer size from adjacent addresses."""
    rows, unsized = [], 0
    for line in output.splitlines():
        match = SYMBOL.fullmatch(line)
        if match is None:
            continue
        name, kind, address, size = match.groups()
        if kind not in TEXT_TYPES:
            continue
        if not size or int(size, 16) == 0:
            unsized += 1
            continue
        rows.append({"name": name, "kind": kind, "address": int(address, 16), "bytes": int(size, 16)})
    if not rows and not unsized:
        raise ValueError("no parseable text symbols (possibly stripped or unsupported)")
    return sorted(rows, key=symbol_order), unsized


def object_report(tool, snapshot):
    if tool["status"] != "available":
        return {"status": "unavailable", "reason": tool["reason"], "object": None}
    output, reason = run_tool(tool["path"], ["-f", "-h", str(snapshot)], 128 * 1024)
    if output is not None:
        try:
            return {"status": "available", "reason": None, "object": parse_object(output)}
        except ValueError as error:
            reason = str(error)
    return {"status": "unavailable", "reason": reason, "object": None}


def symbol_report(tool, snapshot, patterns, top):
    missing = {"status": "unavailable", "reason": tool["reason"], "text_symbols_sized": None,
               "text_symbols_unsized": None, "matching_symbols": None, "rows": []}
    if tool["status"] != "available":
        return missing, []
    output, reason = run_tool(tool["path"],
                              ["--format=posix", "--print-size", "--defined-only", "--demangle",
                               str(snapshot)])
    if output is not None:
        try:
            rows, unsized = parse_symbols(output)
            selected = [row for row in rows if any(fnmatchcase(row["name"], pat) for pat in patterns)]
            return {"status": "available", "reason": None, "text_symbols_sized": len(rows),
                    "text_symbols_unsized": unsized, "matching_symbols": len(selected),
                    "rows": selected[:top]}, rows
        except ValueError as error:
            reason = str(error)
    return {**missing, "reason": reason}, []


def disassemble(tool, snapshot, object_info, symbols, at):
    if at is None:
        return {"status": "not_requested", "reason": None, "symbol": None, "assembly": None}
    matches = [row for row in symbols if row["address"] == at]
    require(matches, "requested disassembly address does not match a sized text symbol")
    require(len({row["bytes"] for row in matches}) == 1, "ambiguous symbol sizes at requested address")
    symbol = matches[0]
    require(symbol["bytes"] <= MAX_DISASSEMBLY_BYTES, "symbol interval exceeds disassembly byte cap")
    stop = at + symbol["bytes"]
    if object_info["status"] != "available":
        return {"status": "unavailable", "reason": object_info["reason"], "symbol": symbol,
                "assembly": None}
    require(any(section["name"] in TEXT_SECTIONS and
                section["address"] <= at < stop <= section["address"] + section["bytes"]
                for section in object_info["object"]["sections"]),
            "symbol interval is not contained in a recognized object text section")
    output, reason = run_tool(tool["path"], [
        "-d", f"--start-address=0x{at:x}", f"--stop-address=0x{stop:x}", str(snapshot)
    ], MAX_ASSEMBLY_OUTPUT)
    if output is not None:
        # Drop the private temporary path and reject an empty annotation result.
        output = output.replace(str(snapshot), "<pinned-artifact>")
        if not re.search(r"(?m)^\s*[0-9a-fA-F]+:\s+[0-9a-fA-F]{2}", output):
            output, reason = None, "no machine instruction rows in objdump output"
    return {"status": "available" if output else "unavailable", "reason": reason,
            "symbol": symbol, "assembly": output}


def collect(args):
    if not args.binary.is_file():
        raise ValueError("release artifact must be a regular file")
    artifact = build_receipt(args.receipt, args.expect_revision, args.expect_sha256, args.lock)
    with TemporaryDirectory(prefix="flux-static-inspect-") as directory:
        snapshot = Path(directory) / "artifact"
        with args.binary.open("rb") as source, snapshot.open("xb") as frozen:
            digest, size = hash_stream(source, MAX_ARTIFACT, frozen)
        require(digest == artifact["binary_sha256"], "artifact bytes do not match pinned SHA-256")
        require(size > 0, "artifact is empty")
        # Both tools inspect exactly the file whose bytes were hashed. Do not
        # set execute bits, use ldd, or run --version on the artifact itself.
        snapshot.chmod(0o400)
        tools = {name: inspect_tool(name) for name in ("nm", "objdump")}
        objects = object_report(tools["objdump"], snapshot)
        names, all_symbols = symbol_report(tools["nm"], snapshot, args.patterns, args.top)
        assembly = disassemble(tools["objdump"], snapshot, objects, all_symbols,
                               args.disassemble_at)
    perf = shutil.which("perf")
    return {
        "schema": SCHEMA, "mode": "static_only", "certified": False,
        "artifact": {**artifact, "bytes": size},
        "tools": tools, "object": objects, "symbols": names, "disassembly": assembly,
        "selection": {"patterns": args.patterns, "top": args.top},
        "sampling": {
            "status": "not_collected" if perf else "unavailable",
            "reason": ("static inspection does not invoke perf or sample workloads"
                       if perf else "perf not found; no samples or hardware counters collected"),
            "samples": None,
        },
    }


def keys(value, names):
    return isinstance(value, dict) and set(value) == set(names.split())


def valid_symbol(row):
    return (keys(row, "name kind address bytes") and text(row["name"])
            and isinstance(row["kind"], str) and row["kind"] in TEXT_TYPES
            and uint(row["address"]) and uint(row["bytes"], positive=True))


def mode_status(value, okay, unavailable):
    return (value.get("status") == okay and value.get("reason") is None) or (
        value.get("status") == unavailable and text(value.get("reason")))


def validate_report(report):
    require(keys(report, "schema mode certified artifact tools object symbols disassembly selection sampling")
            and report["schema"] == SCHEMA and report["mode"] == "static_only"
            and report["certified"] is False, "expected noncertifying static inspection report")
    a = report["artifact"]
    require(keys(a, "revision binary_sha256 cargo_lock_sha256 receipt_sha256 target rustc_vv "
                    "cargo_version rustflags profile provenance bytes")
            and hex_id(REVISION, a["revision"])
            and all(hex_id(HASH, a[k]) for k in ("binary_sha256", "cargo_lock_sha256", "receipt_sha256"))
            and all(text(a[k]) for k in ("target", "cargo_version", "rustc_vv"))
            and bool(re.search(r"(?m)^release: 1\.85\.0$", a["rustc_vv"]))
            and isinstance(a["rustflags"], list) and all(isinstance(x, str) for x in a["rustflags"])
            and a["profile"] == "release" and a["provenance"] == "pinned-bytes-match-build-attestation"
            and uint(a["bytes"], positive=True) and a["bytes"] <= MAX_ARTIFACT, "invalid release artifact record")
    tools = report["tools"]
    require(keys(tools, "nm objdump"), "invalid tool collection")
    for name, tool in tools.items():
        require(keys(tool, "status path version reason") and mode_status(tool, "available", "unavailable")
                and (tool["path"] is None or text(tool["path"]))
                and ((tool["status"] == "available" and text(tool["path"]) and text(tool["version"]))
                     or (tool["status"] == "unavailable" and tool["version"] is None)),
                f"invalid {name} tool status")
    obj = report["object"]
    require(keys(obj, "status reason object") and mode_status(obj, "available", "unavailable"),
            "invalid object status")
    section_info = obj["object"]
    if obj["status"] == "available":
        require(tools["objdump"]["status"] == "available", "object reported without objdump")
        require(keys(section_info, "format architecture sections") and text(section_info["format"])
                and (section_info["architecture"] is None or text(section_info["architecture"]))
                and isinstance(section_info["sections"], list) and bool(section_info["sections"])
                and all(keys(x, "name address bytes") and text(x["name"]) and uint(x["address"])
                        and uint(x["bytes"]) for x in section_info["sections"]), "invalid object sections")
    else:
        require(section_info is None, "unavailable object cannot report sections")
    s = report["symbols"]
    select = report["selection"]
    require(keys(select, "patterns top") and uint(select["top"], positive=True) and select["top"] <= 200
            and isinstance(select["patterns"], list) and 1 <= len(select["patterns"]) <= 32
            and all(text(x) and len(x) <= 512 for x in select["patterns"]), "invalid symbol selection")
    require(keys(s, "status reason text_symbols_sized text_symbols_unsized matching_symbols rows")
            and mode_status(s, "available", "unavailable") and isinstance(s["rows"], list), "invalid symbol status")
    counts = (s["text_symbols_sized"], s["text_symbols_unsized"], s["matching_symbols"])
    if s["status"] == "available":
        require(tools["nm"]["status"] == "available", "symbols reported without nm")
        require(all(uint(x) for x in counts) and 0 < counts[0] + counts[1] and counts[2] <= counts[0]
                and len(s["rows"]) == min(counts[2], select["top"])
                and all(valid_symbol(row) and any(fnmatchcase(row["name"], pat) for pat in select["patterns"])
                        for row in s["rows"])
                and s["rows"] == sorted(s["rows"], key=symbol_order), "invalid symbol ranges, counts or order")
    else:
        require(counts == (None, None, None) and not s["rows"], "unavailable symbols cannot have counts")
    d = report["disassembly"]
    require(keys(d, "status reason symbol assembly")
            and (mode_status(d, "available", "unavailable")
                 or (d["status"] == "not_requested" and d["reason"] is None)), "invalid disassembly status")
    if d["status"] == "available":
        require(obj["status"] == "available" and s["status"] == "available" and valid_symbol(d["symbol"])
                and text(d["assembly"]) and len(d["assembly"].encode("utf-8")) <= MAX_ASSEMBLY_OUTPUT
                and d["symbol"]["bytes"] <= MAX_DISASSEMBLY_BYTES
                and any(section["name"] in TEXT_SECTIONS and section["address"] <= d["symbol"]["address"]
                        and d["symbol"]["address"] + d["symbol"]["bytes"] <= section["address"] + section["bytes"]
                        for section in section_info["sections"]), "invalid disassembly")
    else:
        require(d["assembly"] is None and (d["symbol"] is None if d["status"] == "not_requested"
                 else valid_symbol(d["symbol"])), "unavailable disassembly cannot carry machine code")
    sample = report["sampling"]
    require(keys(sample, "status reason samples") and sample["status"] in ("unavailable", "not_collected")
            and text(sample["reason"]) and sample["samples"] is None,
            "static inspection cannot contain runtime samples")


def arguments(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, nargs="?")
    parser.add_argument("--receipt", type=Path)
    parser.add_argument("--expect-revision")
    parser.add_argument("--expect-sha256")
    parser.add_argument("--lock", type=Path)
    parser.add_argument("--match", dest="patterns", action="append", help="text symbol glob; repeatable")
    parser.add_argument("--top", type=int, default=20, help="report up to this many symbols by size")
    parser.add_argument("--disassemble-at", help="exact sized symbol address from a previous report (0x...)")
    parser.add_argument("--output", type=Path, help="exclusive-create JSON output; default stdout")
    parser.add_argument("--check-report", type=Path, help="validate static schema only, not provenance")
    args = parser.parse_args(argv)
    if args.check_report:
        if any((args.binary, args.receipt, args.expect_revision, args.expect_sha256, args.lock,
                args.patterns, args.disassemble_at, args.output)) or args.top != 20:
            parser.error("--check-report cannot be mixed with inspection inputs")
        return args
    if not all((args.binary, args.receipt, args.expect_revision, args.expect_sha256, args.lock)):
        parser.error("inspection needs binary, release receipt, expected revision and SHA-256, and Cargo.lock")
    args.patterns = args.patterns or ["*"]
    if (not 1 <= args.top <= 200 or len(args.patterns) > 32
            or not all(text(pat) and len(pat) <= 512 for pat in args.patterns)):
        parser.error("expect 1–200 symbols and at most 32 nonempty short glob patterns")
    if args.disassemble_at:
        if not re.fullmatch(rf"0x{HEX}", args.disassemble_at):
            parser.error("--disassemble-at must be a hexadecimal address with 0x prefix")
        args.disassemble_at = int(args.disassemble_at, 16)
    return args


def main(argv=None):
    args = arguments(argv)
    try:
        if args.check_report:
            _, report = load_json(args.check_report, MAX_REPORT)
            validate_report(report)
            print("valid static inspection schema (not throughput or provenance recertification)")
            return 0
        report = collect(args)
        validate_report(report)
        rendered = json.dumps(report, indent=2, sort_keys=True, allow_nan=False) + "\n"
        require(len(rendered.encode("utf-8")) <= MAX_REPORT, "static report exceeds bounded size")
        if args.output:
            with args.output.open("x", encoding="utf-8") as output:
                output.write(rendered)
        else:
            sys.stdout.write(rendered)
        return 0
    except (OSError, ValueError) as error:
        print(f"static inspection rejected: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
