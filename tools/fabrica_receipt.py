#!/usr/bin/env python3
"""Convert complete Fabrica build reports into observation-only Ferrum receipts."""

import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import re
import sys


PIN = "1.85.0"
MATRIX = {
    "control": ("3", "false", "16"), "a": ("3", "false", "1"),
    "b": ("3", "thin", "16"), "c": ("3", "thin", "1"),
    "d": ("3", "fat", "1"), "e": ("2", "thin", "1"),
    "f": ("s", "thin", "1"), "g": ("3", "fat", "4"),
}
SPLITS = ("training", "tuning", "held_out")
PROFILE_KEYS = frozenset({
    "OPT_LEVEL", "LTO", "CODEGEN_UNITS", "DEBUG", "STRIP", "PANIC", "INCREMENTAL",
    "DEBUG_ASSERTIONS", "OVERFLOW_CHECKS",
})


class ReceiptError(ValueError):
    """Report or artifact failed receipt verification."""


def require(condition, message):
    if not condition:
        raise ReceiptError(message)


def strict_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate report key: {key}")
        result[key] = value
    return result


def fingerprint(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def hex_string(value, length, label):
    require(isinstance(value, str) and re.fullmatch(rf"[a-f0-9]{{{length}}}", value),
            f"invalid {label}")
    return value


def checked_file(path, sha, size):
    require(type(size) is int and size > 0, f"invalid size for {path.name}")
    hex_string(sha, 64, f"hash for {path.name}")
    require(not path.is_symlink() and path.is_file() and path.stat().st_size == size,
            f"missing or replaced artifact: {path}")
    require(fingerprint(path) == sha, f"artifact hash mismatch: {path}")
    return path


def report_path(directory, relative):
    path = directory / relative
    require(not Path(relative).is_absolute() and path.is_relative_to(directory)
            and path.resolve() == path,
            f"artifact must be a canonical relative report path: {relative}")
    return path


def checked_toolchain(tool, llvm):
    rustc, cargo = tool["rustc_version"], tool["cargo_version"]
    for output in (rustc, cargo):
        require(re.search(rf"(?m)^release: {re.escape(PIN)}$", output), f"expected pinned release {PIN}")
    release = cargo.splitlines()[0]
    require(release.startswith(f"cargo {PIN} ") and isinstance(llvm, str) and llvm.strip()
            and re.search(rf"(?m)^LLVM version: {re.escape(llvm)}$", rustc),
            "missing or inconsistent Cargo/LLVM identity")
    return rustc, release


def checked_command(argv, target):
    require(isinstance(argv, list) and len(argv) >= 2 and argv[1] == "build"
            and all(isinstance(arg, str) for arg in argv) and "--locked" in argv
            and "--release" in argv and "--profile" not in argv
            and argv.count("--target") == argv.count("--bin") == 1
            and argv[argv.index("--target") + 1:argv.index("--target") + 2] == [target]
            and argv[argv.index("--bin") + 1:argv.index("--bin") + 2] == ["flux"],
            "expected locked release build command for this target")


def checked_profile(profile):
    require(set(profile) == PROFILE_KEYS and all(isinstance(v, str) for v in profile.values()),
            "incomplete release profile settings")
    require((profile["DEBUG"], profile["STRIP"], profile["PANIC"], profile["INCREMENTAL"],
             profile["DEBUG_ASSERTIONS"], profile["OVERFLOW_CHECKS"])
            == ("0", "none", "unwind", "false", "false", "false"),
            "unexpected release profile controls")
    return tuple(profile[k] for k in ("OPT_LEVEL", "LTO", "CODEGEN_UNITS"))


def matrix_build(report, selected):
    require(report["tool"] == "fabrica" and report["status"] == "built"
            and report["full_matrix_built"] is True and selected in MATRIX,
            "complete Control/A–G matrix and a known --variant required")
    rows = {row["id"]: row for row in report["variants"]}
    require(set(rows) == set(MATRIX) and len(rows) == len(report["variants"]),
            "matrix is missing variants or contains duplicate rows")
    target = report["target"]
    for label, row in rows.items():
        require(row["status"] == "built" and row["cargo_profile"] == "release"
                and type(row["measurements"]["exit_code"]) is int and row["measurements"]["exit_code"] == 0
                and checked_profile(row["profile"]) == MATRIX[label],
                f"invalid or incomplete matrix variant: {label}")
        checked_command(row["argv"], target["triple"])
        require(row["environment"]["CARGO_ENCODED_RUSTFLAGS"].split("\x1f") == target["rustflags"]
                and all(row["environment"][f"CARGO_PROFILE_RELEASE_{key}"] == value
                        for key, value in row["profile"].items()),
                f"recorded compiler settings do not match matrix variant: {label}")
    row = rows[selected]
    return {
        "artifact": row["artifact"], "sha256": row["executable_sha256"], "bytes": row["executable_bytes"],
        "profile": row["profile"], "rustflags": target["rustflags"], "target": target["triple"],
        "cpu_policy": target["cpu_policy"], "portable": target["portable_cpu_policy"],
        "tool": report["compiler"], "llvm": report["compiler"]["llvm_version"],
        "lock": report["source"]["cargo_lock_sha256"], "variant": selected,
        "linker": target["linker"],
    }


def pgo_build(report, selected, directory):
    require(report["status"] == "profiled_candidate_checked" and selected in (None, "use"),
            "complete checked PGO candidate required; select only use")
    tool = report["toolchain"]
    target = tool["target"]
    require(set(report["builds"]) == {"generate", "use"}, "PGO requires both distinct builds")
    for row in report["builds"].values():
        checked_command(row["argv"], target)
        hex_string(row["sha256"], 64, "PGO build hash")
    candidate = report["builds"]["use"]
    require(candidate["sha256"] != report["builds"]["generate"]["sha256"], "PGO builds are not distinct")
    profile = report["cargo_profile"]
    checked_profile(profile)
    merged = report["merged_profile"]
    path = checked_file(report_path(directory, merged["path"]), merged["sha256"], merged["bytes"])
    for key in ("Total functions", "Maximum function count"):
        require(type(merged["counts"][key]) is int and merged["counts"][key] > 0,
                "PGO merged profile lacks positive counts")
    # The profile-use path was absolute at build time and may have moved
    # with the report. Its basename and the checked profile digest remain.
    use_flags = [flag for flag in candidate["rustflags"] if flag.startswith("-Cprofile-use=")]
    require(len(use_flags) == 1 and Path(use_flags[0].split("=", 1)[1]).is_absolute()
            and Path(use_flags[0].split("=", 1)[1]).name == path.name,
            "candidate does not name the verified profile")
    corpus = report["corpus"]
    expected, seen = Counter(), Counter()
    raw_paths = set()
    for split in SPLITS:
        require(bool(corpus[split]), f"PGO lacks {split} workloads")
        for item in corpus[split]:
            count = item["repetitions"]
            require(type(count) is int and count > 0, "invalid PGO observation count")
            expected[(split, item["id"], item["stdout_sha256"])] += count
    for item in report["observations"]:
        key = (item["split"], item["id"], item["stdout_sha256"])
        seen[key] += 1
        raw = item.get("raw_profiles", [])
        require(bool(raw) == (item["split"] == "training"), "PGO corpus roles share profile data")
        for row in raw:
            evidence = report_path(directory, row["path"])
            require(evidence not in raw_paths, "PGO training reused a raw profile")
            raw_paths.add(checked_file(evidence, row["sha256"], row["bytes"]))
    require(expected == seen, "PGO observations do not cover the recorded workload split")
    return {
        "artifact": candidate["artifact"], "sha256": candidate["sha256"], "bytes": candidate["bytes"],
        "profile": profile, "rustflags": candidate["rustflags"], "target": target,
        "cpu_policy": "portable" if report["cpu"] == "generic" else report["cpu"],
        "portable": report["portable_cpu_policy"], "tool": tool, "llvm": tool["llvm"],
        "lock": report["source"]["lock_sha256"], "variant": "use", "linker": tool["linker"],
        "pgo_profile_sha256": merged["sha256"],
        "pgo_corpus_sha256": hex_string(corpus["manifest_sha256"], 64, "PGO corpus hash"),
    }


def convert(path, *, selected=None, binary=None, allow_host_specific=False, require_certified=False):
    require(not require_certified, "Fabrica build reports cannot certify performance or a release")
    return convert_bytes(path.read_bytes(), path.resolve().parent, selected=selected, binary=binary,
                         allow_host_specific=allow_host_specific)


def convert_bytes(raw, folder, *, selected=None, binary=None, allow_host_specific=False):
    """Validate a report snapshot; resolve artifact paths at the original report root."""
    report = json.loads(raw, object_pairs_hook=strict_object)
    require(isinstance(report, dict) and type(report["schema"]) is int and report["schema"] == 1
            and report["series"] in ("0.94.01", "0.94.02") and report["release_certified"] is False,
            "expected an experimental Fabrica 0.94.01 or 0.94.02 report")
    build = (matrix_build(report, selected or "control") if report["series"] == "0.94.01"
             else pgo_build(report, selected, folder))
    flags = build["rustflags"]
    require(isinstance(flags, list) and all(isinstance(flag, str) for flag in flags),
            "invalid rustflags")
    if "pgo_profile_sha256" in build:
        other = [flag for flag in flags if not flag.startswith("-Ctarget-cpu=")]
        require(len(other) == 2 and any(f.startswith("-Cprofile-use=") for f in other)
                and "-Cllvm-args=-pgo-warn-missing-function" in other, "unexpected PGO compiler flags")
    else:
        require(len(flags) == 1, "unexpected matrix compiler flags")
    policy = build["cpu_policy"]
    cpus = {"portable": "generic", "native": "native", "x86-64-v3": "x86-64-v3"}
    require(policy in cpus and [flag for flag in flags if flag.startswith("-Ctarget-cpu=")]
            == [f"-Ctarget-cpu={cpus[policy]}"] and build["portable"] is (policy == "portable"),
            "CPU policy conflicts with effective target flags")
    require(policy == "portable" or allow_host_specific,
            "host-specific CPU binary cannot be imported as portable")
    rustc, cargo = checked_toolchain(build["tool"], build["llvm"])
    file = checked_file(binary.absolute() if binary else report_path(folder, build["artifact"]),
                        build["sha256"], build["bytes"])
    require(os.access(file, os.X_OK), "receipt binary is not executable")
    return {
        "schema": "flux-ferrum-build-v1",
        "revision": hex_string(report["source"]["revision"], 40, "source revision"),
        "binary_sha256": build["sha256"],
        "cargo_lock_sha256": hex_string(build["lock"], 64, "Cargo.lock hash"),
        "rustc_vv": rustc,
        "cargo_version": cargo,
        "target": build["target"],
        # Ferrum 0.93.01 does not know release_certified. Keep this label
        # outside its production release / ferrum-* profile allowlist.
        "profile": "fabrica-experimental",
        "rustflags": flags, "locked": True, "clean": True,
        "artifact": str(file), "cargo_profile": "release", "profile_settings": build["profile"],
        "llvm_version": build["llvm"], "cargo_vv": build["tool"]["cargo_version"],
        "linker": build["linker"], "cpu_policy": policy, "portable_cpu_policy": build["portable"],
        "series": report["series"], "variant": build["variant"],
        "source_report_sha256": hashlib.sha256(raw).hexdigest(),
        "release_certified": False, "scope": "observation-only",
        **{key: value for key, value in build.items() if key.startswith("pgo_")},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path, help="Original Fabrica build report.json")
    parser.add_argument("--variant", help="Control/A–G id (default control) or PGO use")
    parser.add_argument("--binary", type=Path, help="Hash-identical relocated candidate")
    parser.add_argument("--output", type=Path, help="Fresh receipt path (default stdout)")
    parser.add_argument("--allow-host-specific", action="store_true")
    parser.add_argument("--require-certified", action="store_true")
    args = parser.parse_args()
    try:
        receipt = convert(args.report, selected=args.variant, binary=args.binary,
                          allow_host_specific=args.allow_host_specific, require_certified=args.require_certified)
        text = json.dumps(receipt, sort_keys=True, indent=2) + "\n"
        if args.output:
            with args.output.open("x", encoding="utf-8") as stream:
                stream.write(text)
        else:
            sys.stdout.write(text)
        return 0
    except (OSError, ValueError, TypeError, KeyError) as failure:
        print(f"Fabrica receipt refused: {failure}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
