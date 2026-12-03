#!/usr/bin/env python3
"""Build Fabrica's controlled Flux release variants; never certify one."""

import argparse
from dataclasses import dataclass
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
CPU_MODES = {"portable": "generic", "x86-64-v3": "x86-64-v3", "native": "native"}
ENV_KEYS = (
    "PATH", "HOME", "USERPROFILE", "SystemRoot", "WINDIR",
    "TMPDIR", "TMP", "TEMP", "SSL_CERT_FILE", "SSL_CERT_DIR",
)


class FabricaError(Exception):
    """Invalid experiment or failed build."""


@dataclass(frozen=True)
class Profile:
    opt: str
    lto: str
    units: int

    def settings(self):
        return {
            "OPT_LEVEL": self.opt,
            "LTO": self.lto,
            "CODEGEN_UNITS": str(self.units),
            "INCREMENTAL": "false",
            "PANIC": "unwind",
            "DEBUG": "0",
            "DEBUG_ASSERTIONS": "false",
            "OVERFLOW_CHECKS": "false",
            "STRIP": "none",
        }


# Cargo release's "false" retains ordinary local ThinLTO where applicable.
MATRIX = {
    "control": Profile("3", "false", 16),
    "a": Profile("3", "false", 1),
    "b": Profile("3", "thin", 16),
    "c": Profile("3", "thin", 1),
    "d": Profile("3", "fat", 1),
    "e": Profile("2", "thin", 1),
    "f": Profile("s", "thin", 1),
    "g": Profile("3", "fat", 4),
}


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def command(args, *, cwd=None, env=None):
    result = subprocess.run(args, cwd=cwd, env=env, capture_output=True, check=False, timeout=30)
    if result.returncode:
        detail = result.stderr.decode("utf-8", "replace").strip()
        raise FabricaError(f"{args[0]} {args[1]} exited {result.returncode}: {detail}")
    return result.stdout.decode("utf-8", "replace").strip()


def clean_source(source):
    git = lambda *args: command(["git", *args], cwd=source)
    if Path(git("rev-parse", "--show-toplevel")).resolve() != source:
        raise FabricaError("--source must be the Git repository root")
    if git("status", "--porcelain=v1", "--untracked-files=all"):
        raise FabricaError("build source is dirty; commit or isolate changes first")
    manifest = source / "Cargo.toml"
    with manifest.open("rb") as stream:
        release = tomllib.load(stream).get("profile", {}).get("release", {})
    controlled = {key.lower().replace("_", "-") for key in MATRIX["control"].settings()}
    if set(release) - controlled:
        raise FabricaError("Cargo.toml contains release controls outside the pinned matrix")
    return {
        "checkout": str(source),
        "revision": git("rev-parse", "HEAD"),
        "tree": git("rev-parse", "HEAD^{tree}"),
        "commit_epoch": int(git("show", "-s", "--format=%ct", "HEAD")),
        "cargo_lock_sha256": sha256(source / "Cargo.lock"),
        "cargo_manifest_sha256": sha256(manifest),
    }


def check_output(source, output):
    if output.exists():
        raise FabricaError(f"output must not already exist: {output}")
    if output.is_relative_to(source):
        result = subprocess.run(
            ["git", "check-ignore", "-q", "--", str(output.relative_to(source))],
            cwd=source, check=False, timeout=30,
        )
        if result.returncode:
            raise FabricaError("--output inside --source must be Git-ignored (e.g. target/fabrica)")


def cargo_configs(source, cargo_home):
    """Permit registry resolution config, never an unseen profile or tool override."""
    configs = {}
    locations = [*(p / ".cargo" for p in (source, *source.parents)), cargo_home]
    for directory in dict.fromkeys(locations):
        for name in ("config", "config.toml"):
            path = directory / name
            if not path.is_file():
                continue
            with path.open("rb") as stream:
                data = tomllib.load(stream)
            if set(data) - {"source", "net"}:
                raise FabricaError(f"uncontrolled Cargo config in {path}; use a clean --cargo-home")
            configs[str(path)] = sha256(path)
    return configs


def version_fields(version):
    return dict(line.split(": ", 1) for line in version.splitlines()[1:] if ": " in line)


def bin_path(name):
    value = shutil.which(str(name))
    if value is None:
        raise FabricaError(f"executable not found: {name}")
    return Path(value).absolute()


def toolchain(location, env):
    if location:
        extension = ".exe" if os.name == "nt" else ""
        cargo, rustc = (bin_path(location / (name + extension)) for name in ("cargo", "rustc"))
    else:
        rustup = bin_path("rustup")
        cargo, rustc = (
            bin_path(command([rustup, "which", "--toolchain", PIN, name]))
            for name in ("cargo", "rustc")
        )
    cargo_version = command([cargo, "-Vv"], env=env)
    rust_version = command([rustc, "-vV"], env=env)
    cv, rv = version_fields(cargo_version), version_fields(rust_version)
    if (cv.get("release") != PIN or rv.get("release") != PIN or not rv.get("host")
            or cv.get("host") != rv.get("host") or not rv.get("LLVM version")):
        raise FabricaError(f"requires matched Cargo/rustc {PIN} with reported host and LLVM")
    return {
        "cargo": str(cargo), "rustc": str(rustc),
        "cargo_sha256": sha256(cargo), "rustc_sha256": sha256(rustc),
        "cargo_version": cargo_version, "rustc_version": rust_version,
        "host": rv["host"], "llvm_version": rv["LLVM version"],
    }


def target_config(args, compiler, env):
    host = compiler["host"]
    target = args.target or host
    arch = target.split("-", 1)[0]
    if (not re.fullmatch(r"[a-zA-Z0-9_.-]+", target) or arch not in {"x86_64", "aarch64"}
            or target not in command([compiler["rustc"], "--print", "target-list"], env=env).splitlines()):
        raise FabricaError("target must be an admitted x86-64 or AArch64 Rust target triple")
    if args.cpu == "x86-64-v3" and arch != "x86_64":
        raise FabricaError("x86-64-v3 requires an x86-64 target")
    if args.cpu == "native" and target != host:
        raise FabricaError("native CPU tuning requires the toolchain's host target")
    if target != host and not args.linker:
        raise FabricaError("cross-target builds require an explicit --linker")
    linker = bin_path(args.linker or "cc")
    flag = f"-Ctarget-cpu={CPU_MODES[args.cpu]}"
    cfg = command([compiler["rustc"], "--target", target, flag, "--print", "cfg"], env=env)
    std = Path(command([compiler["rustc"], "--target", target, "--print", "target-libdir"], env=env))
    return {
        "triple": target,
        "cpu_policy": args.cpu,
        "portable_cpu_policy": args.cpu == "portable",
        "target_features": sorted(re.findall(r'^target_feature="([^"]+)"$', cfg, re.M)),
        "rustflags": [flag],
        "linker": str(linker),
        "linker_sha256": sha256(linker),
        "linker_version": command([linker, "--version"], env=env),
        "target_std_available": any(std.glob("libstd-*.rlib")),
    }


def variants(output, compiler, target, selected, jobs, offline):
    result = []
    triple = target["triple"]
    linker_key = f"CARGO_TARGET_{re.sub(r'[^A-Za-z0-9]', '_', triple.upper())}_LINKER"
    for key in selected:
        profile = MATRIX[key].settings()
        root = output / key
        target_dir = root / "target"
        environment = {
            "RUSTC": compiler["rustc"],
            "CARGO_TARGET_DIR": str(target_dir),
            "CARGO_TERM_COLOR": "never",
            "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(target["rustflags"]),
            linker_key: target["linker"],
            **{f"CARGO_PROFILE_RELEASE_{k}": v for k, v in profile.items()},
        }
        argv = [
            compiler["cargo"], "build", "--locked", "--release", "--bin", "flux",
            "--target", triple, "--jobs", str(jobs),
        ]
        if offline:
            argv.append("--offline")
        file_name = "flux.exe" if "windows" in triple.split("-") else "flux"
        result.append({
            "id": key, "status": "planned", "cargo_profile": "release",
            "profile": profile, "argv": argv, "environment": environment,
            "artifact": str((target_dir / triple / "release" / file_name).relative_to(output)),
            "stdout_log": f"{key}/stdout.log", "stderr_log": f"{key}/stderr.log",
        })
    return result


def build_process(entry, source, output, env):
    """Measure one Cargo child and its reaped descendant high-water RSS, not tree RSS."""
    with (output / entry["stdout_log"]).open("xb") as stdout, (output / entry["stderr_log"]).open("xb") as stderr:
        start = perf_counter_ns()
        with subprocess.Popen(
            entry["argv"], cwd=source, env=env, stdin=subprocess.DEVNULL, stdout=stdout,
            stderr=stderr, start_new_session=os.name == "posix",
        ) as process:
            usage = None
            try:
                if sys.platform.startswith("linux") and hasattr(os, "wait4"):
                    _, status, usage = os.wait4(process.pid, 0)
                    process.returncode = os.waitstatus_to_exitcode(status)
                else:
                    process.wait()
            except KeyboardInterrupt:
                try:
                    if os.name == "posix":
                        os.killpg(process.pid, signal.SIGKILL)
                    else:
                        process.kill()
                except ProcessLookupError:
                    pass
                process.wait()
                raise
            peak = None
            method = None
            if usage is not None and usage.ru_maxrss > 0:
                peak = usage.ru_maxrss * 1024  # Linux reports KiB.
                method = "linux_wait4_maxrss_largest_reaped_process"
            return {
                "exit_code": process.returncode, "wall_ns": perf_counter_ns() - start,
                "peak_rss_bytes": peak, "peak_rss_method": method,
            }


def encode(value):
    return json.dumps(value, indent=2, sort_keys=True) + "\n"


def write_report(output, report):
    path = output / ".report.tmp"
    path.write_text(encode(report), encoding="utf-8")
    path.replace(output / "report.json")


def execute(source, output, report, env, verify_source):
    output.mkdir(parents=True, exist_ok=False)
    report["status"] = "running"
    write_report(output, report)
    status = 0
    for entry in report["variants"]:
        try:
            verify_source()
            (output / entry["id"]).mkdir()
            entry["measurements"] = build_process(entry, source, output, {**env, **entry["environment"]})
            if entry["measurements"]["exit_code"] != 0:
                raise FabricaError(f"Cargo failed; see {entry['stderr_log']}")
            artifact = output / entry["artifact"]
            if (artifact.is_symlink() or not artifact.is_file() or artifact.stat().st_size == 0
                    or not os.access(artifact, os.X_OK)):
                raise FabricaError("Cargo did not produce a nonempty executable at the expected path")
            verify_source()
            entry["executable_sha256"] = sha256(artifact)
            entry["executable_bytes"] = artifact.stat().st_size
            entry["status"] = "built"
        except KeyboardInterrupt:
            entry["status"], entry["error"] = "interrupted", "build interrupted"
            report["status"], status = "interrupted", 130
        except (FabricaError, OSError, ValueError, subprocess.SubprocessError) as failure:
            entry["status"], entry["error"] = "failed", str(failure)
            report["status"], status = "failed", 1
        write_report(output, report)
        if status:
            return status
    report["status"] = "built"
    report["full_matrix_built"] = {entry["id"] for entry in report["variants"]} == set(MATRIX)
    write_report(output, report)
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--output", type=Path, required=True, help="Fresh build/report directory")
    parser.add_argument("--toolchain-bin", type=Path, help="Use installed Rust/Cargo 1.85.0 without rustup")
    parser.add_argument("--cargo-home", type=Path, default=Path(os.getenv("CARGO_HOME") or Path.home() / ".cargo"))
    parser.add_argument("--target", help="Rust target triple; default is compiler host")
    parser.add_argument("--cpu", choices=CPU_MODES, default="portable")
    parser.add_argument("--linker", help="Explicit linker driver; defaults to cc for native target")
    parser.add_argument("--jobs", type=int, default=1)
    parser.add_argument("--variant", choices=MATRIX, action="append", help="Select a subset; default is all variants")
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--dry-run", action="store_true", help="Inspect plan; no Cargo build or output writes")
    args = parser.parse_args()
    if args.jobs < 1 or args.variant and len(set(args.variant)) != len(args.variant):
        parser.error("--jobs must be positive and --variant may not be duplicated")
    source, output, home = args.source.resolve(), args.output.resolve(), args.cargo_home.resolve()
    try:
        check_output(source, output)
        snapshot = clean_source(source)
        configs = cargo_configs(source, home)
        env = {key: os.environ[key] for key in ENV_KEYS if key in os.environ}
        env.update({
            "CARGO_HOME": str(home), "LC_ALL": "C", "TZ": "UTC",
            "SOURCE_DATE_EPOCH": str(snapshot["commit_epoch"]),
        })
        compiler = toolchain(args.toolchain_bin, env)
        target = target_config(args, compiler, env)
        report = {
            "schema": 1, "tool": "fabrica", "series": "0.94.01",
            "status": "planned", "full_matrix_built": False, "release_certified": False,
            "source": snapshot, "compiler": compiler, "target": target,
            "cargo_config_sha256": configs,
            "base_environment": env, "jobs": args.jobs, "offline_requested": args.offline,
            "pgo": {"training_corpus_sha256": None, "profile_sha256": None},
            "variants": variants(output, compiler, target, args.variant or MATRIX, args.jobs, args.offline),
        }
        if args.dry_run:
            print(encode(report), end="")
            return 0
        if not target["target_std_available"]:
            raise FabricaError(f"stdlib for {target['triple']} is not installed in the pinned toolchain")

        def verify_source():
            if clean_source(source) != snapshot or cargo_configs(source, home) != configs:
                raise FabricaError("source, lockfile, or Cargo configuration changed during the matrix")

        status = execute(source, output, report, env, verify_source)
        print(encode(report), end="")
        return status
    except (FabricaError, OSError, ValueError, subprocess.SubprocessError) as failure:
        print(f"Fabrica blocked: {failure}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
