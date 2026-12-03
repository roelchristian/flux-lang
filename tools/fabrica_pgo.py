#!/usr/bin/env python3
"""Train and verify an experimental Flux PGO build; never certify a release."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
from time import perf_counter_ns
import tomllib


PIN = "1.85.0"
SPLITS = ("training", "tuning", "held_out")
SOURCE = Path(__file__).resolve().parents[1]
CORPUS = SOURCE / "benchmarks/fabrica_pgo/corpus.json"
SLUG = re.compile(r"[a-z][a-z0-9-]{0,47}\Z")
HASH = re.compile(r"[0-9a-f]{64}\Z")
PROFILE_ERROR = re.compile(
    r"hash mismatch|control flow change detected|profile data may be out of date"
    r"|(?:malformed|corrupt|invalid|unsupported|mismatched|outdated).*prof(?:ile|data)"
    r"|(?:profile|profdata).*(?:mismatch|failed to read|no such file|out of date)",
    re.IGNORECASE,
)


class PgoError(Exception):
    """Failed prerequisite, profile, or build check."""


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def text_command(args, *, cwd=None, env=None):
    process = subprocess.run(args, cwd=cwd, env=env, capture_output=True, timeout=30, check=False)
    if process.returncode:
        raise PgoError(f"{args[0]} exited {process.returncode}: {process.stderr.decode(errors='replace').strip()}")
    return process.stdout.decode("utf-8").strip()


def snapshot(source):
    def git(*args):
        return text_command(["git", *args], cwd=source)

    if Path(git("rev-parse", "--show-toplevel")).resolve() != source:
        raise PgoError("source must be the Git repository root")
    if git("status", "--porcelain=v1", "--untracked-files=all"):
        raise PgoError("source checkout must be clean")
    release = tomllib.loads((source / "Cargo.toml").read_text(encoding="utf-8")).get("profile", {}).get("release", {})
    if set(release) - {name.lower().replace("_", "-") for name in release_profile("3", "thin", 1)}:
        raise PgoError("Cargo.toml contains release controls outside the experiment")
    return {
        "revision": git("rev-parse", "HEAD"), "tree": git("rev-parse", "HEAD^{tree}"),
        "lock_sha256": digest(source / "Cargo.lock"), "manifest_sha256": digest(source / "Cargo.toml"),
        "commit_epoch": git("show", "-s", "--format=%ct", "HEAD"),
    }


def output_policy(source, output):
    if output.exists() or any(ord(char) < 32 or char == "%" for char in str(output)):
        raise PgoError("output directory must be fresh and cannot contain '%' or control characters")
    if output.is_relative_to(source) and subprocess.run(
        ["git", "check-ignore", "-q", "--", str(output.relative_to(source))],
        cwd=source, timeout=30, check=False,
    ).returncode:
        raise PgoError("output inside the source checkout must be Git-ignored")


def corpus_plan(source, manifest):
    """Freeze exact source/golden hashes, rejecting all overlapping workload bytes."""
    raw = manifest.read_bytes()
    data = json.loads(raw)
    if (not isinstance(data, dict) or set(data) != {"schema", *SPLITS}
            or type(data["schema"]) is not int or data["schema"] != 1):
        raise PgoError("expected workload corpus schema 1 and exactly three splits")
    seen_ids = set()
    seen_paths = set()
    seen_content = set()
    families = {}
    plan = {}
    runs = 0
    for split in SPLITS:
        rows = data[split]
        if not isinstance(rows, list) or not 1 <= len(rows) <= 64:
            raise PgoError(f"{split} requires between 1 and 64 workloads")
        plan[split], families[split] = [], set()
        for row in rows:
            if not isinstance(row, dict) or set(row) != {"id", "family", "path", "repetitions", "stdout_sha256"}:
                raise PgoError(f"invalid workload fields in {split}")
            key, family, path, count, golden = (row[k] for k in ("id", "family", "path", "repetitions", "stdout_sha256"))
            if (not isinstance(key, str) or not SLUG.fullmatch(key)
                    or not isinstance(family, str) or not SLUG.fullmatch(family)
                    or not isinstance(path, str) or Path(path).is_absolute() or not path.endswith(".flx")
                    or not isinstance(golden, str) or not HASH.fullmatch(golden)
                    or type(count) is not int or not 1 <= count <= (64 if split == "training" else 1)):
                raise PgoError(f"invalid workload identity, path, repetitions or golden in {split}")
            script = (source / path).resolve()
            if script != source / path or not script.is_relative_to(source) or not script.is_file():
                raise PgoError(f"workload path must be a canonical .flx file beneath the source root: {path}")
            blob = digest(script)
            if key in seen_ids or script in seen_paths or blob in seen_content:
                raise PgoError(f"duplicate or overlapping workload: {key}")
            seen_ids.add(key)
            seen_paths.add(script)
            seen_content.add(blob)
            families[split].add(family)
            plan[split].append({
                "id": key, "family": family, "path": path, "source_sha256": blob,
                "repetitions": count, "stdout_sha256": golden,
            })
            runs += count
    if runs > 512 or not (families["held_out"] - families["training"] - families["tuning"]):
        raise PgoError("corpus exceeds run budget or has no untrained held-out family")
    return {"manifest_sha256": hashlib.sha256(raw).hexdigest(), **plan}


def cargo_configs(source, home):
    checked = {}
    for folder in dict.fromkeys([*(p / ".cargo" for p in (source, *source.parents)), home]):
        for name in ("config", "config.toml"):
            path = folder / name
            if path.exists():
                with path.open("rb") as stream:
                    if set(tomllib.load(stream)) - {"source", "net"}:
                        raise PgoError(f"uncontrolled Cargo configuration: {path}")
                checked[str(path)] = digest(path)
    return checked


def executable(path):
    found = shutil.which(str(path))
    if found is None:
        raise PgoError(f"executable not found: {path}")
    return Path(found).absolute()


def pinned_tools(directory, env, linker_name="cc"):
    extension = ".exe" if os.name == "nt" else ""
    if directory:
        cargo, rustc = (executable(directory / (name + extension)) for name in ("cargo", "rustc"))
    else:
        rustup = executable("rustup")
        cargo, rustc = (
            executable(text_command([rustup, "which", "--toolchain", PIN, name]))
            for name in ("cargo", "rustc")
        )
    cv = text_command([cargo, "-Vv"], env=env)
    rv = text_command([rustc, "-vV"], env=env)
    fields = lambda info: dict(line.split(": ", 1) for line in info.splitlines() if ": " in line)
    host = fields(rv).get("host")
    llvm = fields(rv).get("LLVM version")
    if (fields(cv).get("release") != PIN or fields(rv).get("release") != PIN
            or fields(cv).get("host") != host or not host or not llvm):
        raise PgoError(f"requires matched Cargo/rustc {PIN} with host and LLVM version")
    sysroot = Path(text_command([rustc, "--print", "sysroot"], env=env)).resolve()
    profdata_path = sysroot / "lib" / "rustlib" / host / "bin" / ("llvm-profdata" + extension)
    if not profdata_path.is_file() or not os.access(profdata_path, os.X_OK):
        raise PgoError(f"pinned llvm-profdata is unavailable: {profdata_path}; install llvm-tools-preview for {PIN}")
    if not profdata_path.resolve().is_relative_to(sysroot):
        raise PgoError("llvm-profdata must resolve inside the pinned Rust sysroot")
    pv = text_command([profdata_path, "--version"], env=env)
    match = re.search(r"\bLLVM version (\d+)", pv)
    if not match or match.group(1) != llvm.split(".")[0]:
        raise PgoError("llvm-profdata version does not match pinned Rust LLVM")
    linker = executable(linker_name)
    target_cfg = text_command([rustc, "--target", host, "--print", "target-libdir"], env=env)
    if not any(Path(target_cfg).glob("libstd-*.rlib")):
        raise PgoError("the host standard library is not installed in the pinned toolchain")
    return {
        "cargo": str(cargo), "rustc": str(rustc), "llvm_profdata": str(profdata_path),
        "cargo_version": cv, "rustc_version": rv, "llvm_profdata_version": pv,
        "llvm_profdata_sha256": digest(profdata_path), "target": host, "llvm": llvm,
        "linker": str(linker), "linker_version": text_command([linker, "--version"], env=env),
    }


def release_profile(opt, lto, units):
    return {
        "OPT_LEVEL": opt, "LTO": lto, "CODEGEN_UNITS": str(units),
        "DEBUG": "0", "STRIP": "none", "PANIC": "unwind", "INCREMENTAL": "false",
        "DEBUG_ASSERTIONS": "false", "OVERFLOW_CHECKS": "false",
    }


def write_report(output, report):
    text = json.dumps(report, sort_keys=True, indent=2) + "\n"
    temporary = output / ".report.tmp"
    temporary.write_text(text, encoding="utf-8")
    temporary.replace(output / "report.json")


def run_step(logs, name, argv, env, cwd, timeout):
    stdout, stderr = (logs / f"{name}.{channel}.log" for channel in ("out", "err"))
    start = perf_counter_ns()
    with stdout.open("xb") as out, stderr.open("xb") as err:
        with subprocess.Popen(
            argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=err,
            start_new_session=os.name == "posix",
        ) as process:
            try:
                process.wait(timeout=timeout)
            except (KeyboardInterrupt, subprocess.TimeoutExpired):
                try:
                    if os.name == "posix":
                        os.killpg(process.pid, signal.SIGKILL)
                    else:
                        process.kill()
                except ProcessLookupError:
                    pass
                process.wait()
                raise
    if process.returncode:
        raise PgoError(f"{name} exited {process.returncode}; see {stderr.name}")
    return stdout, stderr, perf_counter_ns() - start


def checked_profiles(directory, prefix):
    found = sorted(directory.glob(f"{prefix}-*.profraw"))
    if not found or any(p.is_symlink() or not p.is_file() or p.stat().st_size == 0 for p in found):
        raise PgoError(f"no fresh nonempty raw profile for {prefix}")
    return found


def profile_counts(summary):
    values = {}
    for key in ("Total functions", "Maximum function count"):
        match = re.search(rf"^{key}:\s*([0-9]+)\s*$", summary, re.M)
        if match is None or not int(match.group(1)):
            raise PgoError(f"merged profile has no positive {key.lower()}")
        values[key] = int(match.group(1))
    return values


def build_variant(output, mode, compiler, profile, cpu, env, source, timeout, offline, jobs, run):
    target = compiler["target"]
    target_dir = output / mode
    if target_dir.exists():
        raise PgoError(f"Cargo target directory is not fresh: {target_dir}")
    encoded = [f"-Ctarget-cpu={cpu}", (
        f"-Cprofile-generate={output / 'compiler-profiles'}" if mode == "generate"
        else f"-Cprofile-use={output / 'merged.profdata'}"
    )]
    if mode == "use":
        encoded.append("-Cllvm-args=-pgo-warn-missing-function")
    linker_key = f"CARGO_TARGET_{re.sub(r'[^A-Za-z0-9]', '_', target.upper())}_LINKER"
    build_env = {
        **env, "RUSTC": compiler["rustc"], "CARGO_TARGET_DIR": str(target_dir),
        "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(encoded), "CARGO_TERM_COLOR": "never",
        linker_key: compiler["linker"],
        **{f"CARGO_PROFILE_RELEASE_{name}": value for name, value in profile.items()},
    }
    argv = [
        compiler["cargo"], "build", "--locked", "--release", "--bin", "flux",
        "--target", target, "--jobs", str(jobs),
    ]
    if offline:
        argv.append("--offline")
    stdout, stderr, wall = run(output / "logs", f"build-{mode}", argv, build_env, source, timeout)
    warnings = stderr.read_text(encoding="utf-8", errors="replace")
    if mode == "use" and PROFILE_ERROR.search(warnings):
        raise PgoError("LLVM rejected or mismatched profile data; see build-use.err.log")
    binary = target_dir / target / "release" / ("flux.exe" if "windows" in target else "flux")
    if binary.is_symlink() or not binary.is_file() or not binary.stat().st_size or not os.access(binary, os.X_OK):
        raise PgoError(f"build-{mode} did not produce the expected executable")
    receipt = {
        "artifact": str(binary.relative_to(output)), "sha256": digest(binary),
        "bytes": binary.stat().st_size, "rustflags": encoded, "argv": argv, "build_wall_ns": wall,
        "logs": [stdout.name, stderr.name],
        "missing_profile_warning_lines": sum(
            ("no profile data available" in line.lower() or "missing profile" in line.lower())
            for line in warnings.splitlines()
        ),
    }
    return binary, receipt


def train_and_check(output, source, plan, env, options, verify, run=run_step):
    # Never reuse a raw, training, Cargo, or merged-profile directory.
    output.mkdir(exist_ok=False, parents=True)
    logs = output / "logs"
    logs.mkdir()
    plan.update(status="running", observations=[], builds={})
    write_report(output, plan)
    try:
        verify()
        def build(mode):
            return build_variant(
                output, mode, plan["toolchain"], plan["cargo_profile"], plan["cpu"],
                env, source, options.build_timeout, options.offline, options.jobs, run,
            )

        instrumented, plan["builds"]["generate"] = build("generate")
        write_report(output, plan)
        raw = output / "training-raw"
        raw.mkdir()
        collected = {}

        def observe(binary, split, rows):
            for workload in rows:
                for index in range(workload["repetitions"]):
                    prefix = f"{split}-{workload['id']}.{index + 1}"
                    flags = {"LLVM_PROFILE_FILE": str(raw / f"{prefix}-%p-%m.profraw")} if split == "training" else {}
                    stdout, stderr, _ = run(
                        logs, prefix, [str(binary), workload["path"]], {**env, "NO_COLOR": "1", **flags},
                        source, options.workload_timeout,
                    )
                    observed = digest(stdout)
                    if stderr.stat().st_size or observed != workload["stdout_sha256"]:
                        raise PgoError(f"{prefix} changed stdout or diagnostics; see workload logs")
                    evidence = {
                        "split": split, "id": workload["id"], "stdout_sha256": observed, "logs": [stdout.name, stderr.name],
                    }
                    if split == "training":
                        files = checked_profiles(raw, prefix)
                        for file in files:
                            if file in collected:
                                raise PgoError(f"training run reused a raw profile: {file.name}")
                            collected[file] = digest(file)
                        evidence["raw_profiles"] = [
                            {"path": str(file.relative_to(output)), "sha256": collected[file], "bytes": file.stat().st_size}
                            for file in files
                        ]
                    plan["observations"].append(evidence)

        observe(instrumented, "training", plan["corpus"]["training"])
        outputs = set(raw.iterdir())
        if outputs != set(collected) or len(outputs) > 4096:
            raise PgoError("unexpected or excessive training profile files")
        verify()
        merged = output / "merged.profdata"
        tool = plan["toolchain"]["llvm_profdata"]
        _, stderr, _ = run(logs, "merge", [tool, "merge", "-o", str(merged), *map(str, sorted(collected))],
                           env, source, options.build_timeout)
        if stderr.stat().st_size or merged.is_symlink() or not merged.is_file() or not merged.stat().st_size:
            raise PgoError("profile merge warned or did not produce a fresh nonempty profile")
        summary, stderr, _ = run(logs, "profile-summary", [tool, "show", "--counts", str(merged)],
                                 env, source, options.build_timeout)
        if stderr.stat().st_size:
            raise PgoError("merge validation emitted diagnostics")
        plan["merged_profile"] = {
            "path": merged.name, "sha256": digest(merged), "bytes": merged.stat().st_size,
            "counts": profile_counts(summary.read_text(encoding="utf-8")),
        }
        write_report(output, plan)
        candidate, plan["builds"]["use"] = build("use")
        if (plan["builds"]["generate"]["sha256"] == plan["builds"]["use"]["sha256"]
                or digest(merged) != plan["merged_profile"]["sha256"]):
            raise PgoError("profile-use did not preserve a distinct candidate and its exact merged input")
        for split in ("tuning", "held_out"):
            observe(candidate, split, plan["corpus"][split])
        if (set(raw.iterdir()) != outputs or any(path.is_symlink() or digest(path) != sha
                                                for path, sha in collected.items())
                or merged.is_symlink() or digest(merged) != plan["merged_profile"]["sha256"]):
            raise PgoError("non-training executions changed the training profiles or merged input")
        verify()
        plan["status"] = "profiled_candidate_checked"
        return 0
    except KeyboardInterrupt:
        plan.update(status="interrupted", error="interrupted during PGO")
        return 130
    except (PgoError, OSError, ValueError, subprocess.SubprocessError) as failure:
        plan.update(status="failed", error=str(failure))
        return 1
    finally:
        write_report(output, plan)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=SOURCE)
    parser.add_argument("--corpus", type=Path, default=CORPUS)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--toolchain-bin", type=Path)
    parser.add_argument("--linker", default="cc", help="Host linker driver (default: cc)")
    parser.add_argument("--cargo-home", type=Path, default=Path(os.getenv("CARGO_HOME") or Path.home() / ".cargo"))
    parser.add_argument("--cpu", choices=("generic", "native"), default="generic")
    parser.add_argument("--opt-level", choices=("2", "3", "s"), default="3")
    parser.add_argument("--lto", choices=("false", "thin", "fat"), default="thin")
    parser.add_argument("--codegen-units", choices=(1, 4, 16), type=int, default=1)
    parser.add_argument("--jobs", type=int, default=1)
    parser.add_argument("--build-timeout", type=int, default=3600)
    parser.add_argument("--workload-timeout", type=int, default=60)
    parser.add_argument("--offline", action="store_true")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--dry-run", action="store_true", help="Check split and plan without Cargo/LLVM")
    mode.add_argument("--preflight", action="store_true", help="Verify pinned tools without building")
    args = parser.parse_args()
    if min(args.jobs, args.build_timeout, args.workload_timeout) < 1:
        parser.error("jobs and timeouts must be positive")
    try:
        source, corpus, output, home = (path.resolve() for path in
                                         (args.source, args.corpus, args.output, args.cargo_home))
        output_policy(source, output)
        baseline = snapshot(source)
        configurations = cargo_configs(source, home)
        planned = corpus_plan(source, corpus)
        verify = lambda: check_snapshot(source, baseline, home, configurations, corpus, planned)
        env = {key: os.environ[key] for key in (
            "PATH", "HOME", "USERPROFILE", "SystemRoot", "WINDIR", "TMPDIR", "TEMP", "TMP",
            "SSL_CERT_FILE", "SSL_CERT_DIR",
        ) if key in os.environ}
        env.update(CARGO_HOME=str(home), LC_ALL="C", TZ="UTC", SOURCE_DATE_EPOCH=baseline["commit_epoch"])
        plan = {
            "schema": 1, "series": "0.94.02", "status": "planned", "release_certified": False,
            "source": baseline, "corpus": planned, "cargo_config_sha256": configurations,
            "toolchain": None, "cargo_profile": release_profile(args.opt_level, args.lto, args.codegen_units),
            "cpu": args.cpu, "portable_cpu_policy": args.cpu == "generic",
            "jobs": args.jobs, "offline_requested": args.offline,
            "linker_requested": args.linker, "cargo_home": str(home),
            "build_timeout_seconds": args.build_timeout, "workload_timeout_seconds": args.workload_timeout,
            "phases": ["generate", "training", "merge", "use", "tuning", "held_out"],
        }
        status = 0
        if not args.dry_run:
            plan["toolchain"] = pinned_tools(args.toolchain_bin, env, args.linker)
            if args.preflight:
                plan["status"] = "toolchain_verified"
            else:
                status = train_and_check(output, source, plan, env, args, verify)
        print(json.dumps(plan, sort_keys=True, indent=2))
        return status
    except (PgoError, OSError, ValueError, subprocess.SubprocessError) as failure:
        print(f"Fabrica PGO blocked: {failure}", file=sys.stderr)
        return 2


def check_snapshot(source, expected_source, home, configurations, corpus, planned):
    if (snapshot(source) != expected_source or cargo_configs(source, home) != configurations
            or corpus_plan(source, corpus) != planned):
        raise PgoError("build source, corpus or Cargo configuration changed")


if __name__ == "__main__":
    sys.exit(main())
