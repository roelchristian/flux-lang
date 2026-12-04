#!/usr/bin/env python3
"""Collect or check candidate-bound cross-platform evidence, never cutover approval."""
import argparse
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RUST = "1.85.0"
RUST_COMMIT = "4d91de4e48198da2e33413efdcd9cd2cc0c46688"
PLATFORMS = {
    "linux-x64": ("Linux", "x64", "x86_64-unknown-linux-gnu"),
    "windows-x64": ("Windows", "x64", "x86_64-pc-windows-msvc"),
    "macos-arm64": ("Darwin", "arm64", "aarch64-apple-darwin"),
}
MEASUREMENT_PROVIDERS = {
    "linux-x64": "Linux process peak RSS, with units and collection method",
    "windows-x64": "Windows process peak working set, with units and collection method",
    "macos-arm64": "Darwin process peak RSS, with units and collection method",
}
FEATURES = {"ordinary": (), "audit": ("backend-audit",)}
SHA = re.compile(r"[0-9a-f]{40}")
DIGEST = re.compile(r"[0-9a-f]{64}")
RUN = re.compile(r"[1-9][0-9]*\.[1-9][0-9]*")
COUNTS = (
    "reference_eval_entries", "reference_reentries_refused", "hir_eval_entries",
    "hir_root_action_entries", "hir_fallback_entries", "unsupported_entries",
    "image_entries", "vm_instructions",
)
REQUIRED_TESTS = (
    "execution_ir::prepared_and_independently_readmitted_ir_use_the_same_reference_execution",
    "electio::independent_hir_host_grants_cancellation_and_entry_diagnostics",
    "electio::nested_host_runs_do_not_change_an_already_running_machine",
    "registrum_runs_deep_non_tail_mutual_and_tail_calls_on_a_small_native_stack",
)


@dataclass(frozen=True)
class Probe:
    name: str
    argv: tuple
    status: int
    output: bytes
    route: str
    source: str | None = None
    stdin: bytes = b""
    vm_paths: tuple = ()


CLOSED = "transitus/closed-root.flx"
PROBES = (
    Probe("cli", (), 42, b"", "cli", CLOSED),
    Probe("checked-alias", ("run-hir",), 42, b"", "cli", CLOSED),
    Probe("phases", ("phases",), 0, b"", "phases", CLOSED),
    Probe("profile", ("profile",), 42, b"", "profile", CLOSED),
    Probe("repl", ("repl",), 0, b"42 : n\n", "repl", stdin=b"+ 40n 2n\n:quit\n"),
    Probe("host-cleanup", (), 19, b"primary failure\n", "cli", "actio_iii/owned-cleanup.flx"),
    Probe("traversal", (), 0, b"?1 []\n?1 [2 4]\n?0\nok []\nok [2 4]\nerr 44\n",
          "cli", "traversatio_v/owned-contextual.flx",
          vm_paths=(("traversal_published", 6), ("traversal_callback_returned", 8))),
    Probe("query-stream-fold", (), 0, b"before\n[{id := 1}]\nafter\n",
          "cli", "nucleus_ii/ready-in-query.flx",
          vm_paths=(("query_published", 1), ("stream_callback_returned", 2),
                    ("seeded_fold_published", 1))),
    Probe("staged-once", (), 0, b"staged input\narray [3 2] [0 -0 -1 -3 2 4]\n",
          "cli", "nucleus_ii/staged-once.flx"),
)


INPUT_FILES = (
    "Cargo.toml", "Cargo.lock",
    *sorted({f"benchmarks/{probe.source}" for probe in PROBES if probe.source}),
)


def candidate_inputs(checkout, candidate):
    """Read the authoritative tracked bytes from an inert candidate checkout."""
    if not SHA.fullmatch(candidate):
        raise ValueError("invalid candidate SHA")

    def git(*args):
        return subprocess.run(
            ["git", *args], cwd=checkout, env=environment(), capture_output=True,
            check=True, timeout=30,
        ).stdout

    try:
        top = Path(git("rev-parse", "--show-toplevel").decode().strip())
        if top.resolve() != checkout.resolve(strict=True):
            raise ValueError("candidate input directory is not its own checkout root")
        if git("rev-parse", "--verify", "HEAD").decode("ascii").strip() != candidate:
            raise ValueError("candidate input checkout is at another revision")
        return {path: hashlib.sha256(git("show", f"{candidate}:{path}")).hexdigest()
                for path in INPUT_FILES}
    except subprocess.SubprocessError as error:
        raise ValueError("could not read the pinned candidate input blobs") from error


def verify_worktree_inputs(checkout, inputs):
    for path, expected in inputs.items():
        if file_digest(artifact(checkout, path)) != expected:
            raise ValueError(f"candidate worktree input differs from Git: {path}")


def identity(candidate, run):
    if not SHA.fullmatch(candidate) or not RUN.fullmatch(run):
        raise ValueError("expected a full lowercase candidate SHA and a run ID of NUMBER.ATTEMPT")


def file_digest(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular artifact: {path.name}")
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def artifact(base, rel):
    path = base / rel
    for parent in (path, *path.parents):
        if parent == base:
            if parent.is_symlink():
                raise ValueError("unsafe platform directory")
            break
        if parent.is_symlink():
            raise ValueError(f"unsafe artifact: {rel}")
    return path


def distinct(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key: {key}")
        result[key] = value
    return result


def reject_constant(value):
    raise ValueError(f"invalid JSON numeric constant: {value}")


def decode_json(raw):
    return json.loads(raw, object_pairs_hook=distinct, parse_constant=reject_constant)


def read_json(path, limit=1024 * 1024):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or non-regular receipt: {path.name}")
    with path.open("rb") as source:
        raw = source.read(limit + 1)
    if not 0 < len(raw) <= limit:
        raise ValueError(f"empty or oversized receipt: {path.name}")
    value = decode_json(raw)
    if type(value) is not dict:
        raise ValueError(f"not a JSON object: {path.name}")
    return value


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2, allow_nan=False) + "\n", encoding="utf-8")


def host_arch(machine):
    return {"x86_64": "x64", "amd64": "x64", "aarch64": "arm64", "arm64": "arm64"}.get(
        machine.lower(), machine
    )


def environment(extra=None):
    skip = {
        "CARGO_BUILD_TARGET", "CARGO_ENCODED_RUSTFLAGS", "CARGO_TARGET_DIR", "RUSTFLAGS",
        "RUSTC", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER",
        "CARGO_BUILD_RUSTC", "CARGO_BUILD_RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
    }
    env = {key: value for key, value in os.environ.items()
           if not key.upper().startswith(("FLUX_", "CARGO_PROFILE_"))
           and key.upper() not in skip
           and not (key.upper().startswith("CARGO_TARGET_") and key.upper().endswith("_RUSTFLAGS"))}
    return {**env, "CARGO_INCREMENTAL": "0", "CARGO_PROFILE_TEST_DEBUG": "0", **(extra or {})}


def probe_id(feature, optimize, probe, backend):
    return f"{feature}-o{optimize}-{probe.name}-{backend}"


def expected_steps():
    steps = dict.fromkeys(("git-head", "git-clean", "git-head-final", "git-clean-final",
                           "rustup-rustc", "rustc", "cargo", "receipt-tests", "fmt"), 0)
    for feature in FEATURES:
        for label in ("clippy", "build", "version"):
            steps[f"{feature}-{label}"] = 0
        for optimize in (0, 1):
            steps[f"{feature}-tests-o{optimize}"] = 0
            for probe in PROBES:
                for backend in ("hir", "vm"):
                    steps[probe_id(feature, optimize, probe, backend)] = probe.status
    return steps


def build_receipt(candidate, target, sha256, version):
    # Exact Mensura VI build identity, not a performance report. The outer
    # platform record remains authoritative for the feature configuration.
    return {"schema": 1, "revision": candidate, "profile": "release", "toolchain": RUST,
            "target": target, "version": version, "sha256": sha256}


def read_log(base, name, stream):
    path = artifact(base, f"logs/{name}.{stream}")
    limit = 32 * 1024 * 1024
    with path.open("rb") as source:
        raw = source.read(limit + 1)
    if len(raw) > limit:
        raise ValueError("oversized command output")
    return raw


def verify_probe(base, name, feature, probe, backend, sidecar_sha=None):
    stdout, stderr = (read_log(base, name, stream) for stream in ("stdout", "stderr"))
    if stdout != probe.output:
        raise ValueError("output differs from the explicit golden result")
    if probe.route == "profile":
        if not stderr.startswith(b"Resource profile"):
            raise ValueError("resource-profile route did not emit its report")
    elif probe.route == "phases":
        if not stderr.startswith(b"parse_ns\t") or b"\neval_ns\t" not in stderr:
            raise ValueError("phase route did not emit its report")
    elif stderr:
        raise ValueError("unexpected source diagnostic or console output on stderr")
    sidecar = artifact(base, f"audit/{name}.jsonl")
    if feature == "ordinary":
        if sidecar.exists() or sidecar.is_symlink() or sidecar_sha is not None:
            raise ValueError("normal binary emitted an audit sidecar")
        return
    if sidecar.is_symlink() or not sidecar.is_file():
        raise ValueError("missing strict audit sidecar")
    with sidecar.open("rb") as source:
        raw = source.read(65537)
    if not raw or len(raw) > 65536 or not raw.endswith(b"\n") or raw.count(b"\n") != 1:
        raise ValueError("strict audit must contain exactly one bounded row")
    if hashlib.sha256(raw).hexdigest() != sidecar_sha:
        raise ValueError("strict audit sidecar SHA-256 mismatch")
    row = decode_json(raw)
    if (not isinstance(row, dict) or type(row.get("schema")) is not int or row["schema"] != 2
            or row.get("reference_audit") != "strict" or row.get("route") != probe.route
            or row.get("backend") != backend):
        raise ValueError("wrong audit schema, mode, route, or executed backend")
    if any(type(row.get(name)) is not int or row[name] < 0 for name in COUNTS):
        raise ValueError("strict audit counters missing or malformed")
    if row["unsupported_entries"] or row["reference_reentries_refused"] or row["hir_fallback_entries"]:
        raise ValueError("admission, fallback, or reference-refusal counter is nonzero")
    paths = row.get("paths")
    if (type(paths) is not dict or any(type(n) is not int or n < 0 for n in paths.values())
            or paths.get("scalar") != row["vm_instructions"]):
        raise ValueError("strict path counts are malformed or contradict scalar dispatch")
    if backend == "vm":
        if (not row["vm_instructions"] or not row["image_entries"]
                or any(row[k] for k in ("reference_eval_entries", "hir_eval_entries",
                                        "hir_root_action_entries"))):
            raise ValueError("no executed VM instructions, or reference work was observed")
        required = (*probe.vm_paths, ("root_action_constructed", 1), ("root_action_forced", 1))
        if any(paths.get(key) != value for key, value in required):
            raise ValueError("root or native continuation witness missing or incorrect")
    elif (row["vm_instructions"] or row["image_entries"]
          or not row["reference_eval_entries"] or not row["hir_eval_entries"]
          or any(paths.get(key) != 0 for key in ("root_action_constructed", "root_action_forced"))
          or row["hir_root_action_entries"] != 1):
        raise ValueError("explicit HIR dispatch was not isolated from the VM")


def numerical_metric(log, key):
    prefix = key.encode() + b"\t"
    matches = [line[len(prefix):] for line in log.splitlines() if line.startswith(prefix)]
    if len(matches) != 1 or not re.fullmatch(rb"[0-9]+", matches[0]):
        raise ValueError(f"missing or ambiguous logical counter: {key}")
    return int(matches[0])


def rust_identity(raw, expected_target):
    fields = dict(line.split(": ", 1) for line in raw.decode().splitlines() if ": " in line)
    if (fields.get("release") != RUST or fields.get("host") != expected_target
            or fields.get("commit-hash") != RUST_COMMIT):
        raise ValueError("unexpected rustc release, commit identity, or host target")
    return fields["commit-hash"]


def pending(platform_id):
    return {
        "performance": {"status": "missing", "source": "B15–B18 paired release evidence not collected here"},
        "peak_process_memory": {
            "status": "missing" if platform_id == "linux-x64" else "unsupported",
            "source": MEASUREMENT_PROVIDERS[platform_id] + " not supplied",
        },
    }


def verify_platform(directory, platform_id, candidate, run, inputs):
    """Validate contents, not artifact presence or the CI job's status."""
    issues = []
    try:
        receipt = read_json(artifact(directory, "platform.json"))
    except (ValueError, OSError) as error:
        return [f"receipt missing or invalid: {error}"]
    system, arch, target = PLATFORMS[platform_id]
    for key, expected in {
        "schema": 1, "revision": candidate, "run": run, "platform": platform_id,
        "system": system, "architecture": arch, "rust_toolchain": RUST, "target": target,
    }.items():
        if type(receipt.get(key)) is not type(expected) or receipt[key] != expected:
            issues.append(f"wrong {key}")
    if not isinstance(receipt.get("kernel"), str) or not receipt["kernel"]:
        issues.append("missing operating-system version")
    trusted_inputs = inputs if type(inputs) is dict else {}
    if (set(trusted_inputs) != set(INPUT_FILES)
            or not all(isinstance(value, str) and DIGEST.fullmatch(value)
                       for value in trusted_inputs.values())
            or receipt.get("candidate_inputs") != trusted_inputs):
        issues.append("candidate input hashes do not match the pinned Git blobs")
    if receipt.get("collector_sha256") != file_digest(Path(__file__)):
        issues.append("collector and trusted checker revisions differ")
    if "collection_error" in receipt:
        issues.append("collector reported an error")
    if receipt.get("measurements") != pending(platform_id):
        issues.append("unexpected performance or process-memory claims")
    steps = receipt.get("steps")
    if type(steps) is not dict:
        return issues + ["command evidence missing"]
    expected = expected_steps()
    if set(steps) - set(expected):
        issues.append("unknown commands in platform evidence")
    for name, status in expected.items():
        step = steps.get(name)
        if type(step) is not dict:
            issues.append(f"{name}: missing")
            continue
        result = step.get("exit")
        if type(result) is not int or result != status or step.get("timeout") is not False:
            issues.append(f"{name}: failed (exit={result!r}, expected={status})")
        for stream in ("stdout", "stderr"):
            try:
                actual = file_digest(artifact(directory, f"logs/{name}.{stream}"))
                if actual != step.get(f"{stream}_sha256"):
                    raise ValueError("log digest mismatch")
            except (OSError, ValueError) as error:
                issues.append(f"{name}.{stream}: {error}")
    try:
        for name in ("git-head", "git-head-final"):
            if read_log(directory, name, "stdout").decode().strip() != candidate:
                raise ValueError("checkout log doesn't name the candidate")
        if rust_identity(read_log(directory, "rustc", "stdout"), target) != receipt.get("rust_commit"):
            raise ValueError("Rust compiler commit log doesn't match receipt")
    except (OSError, ValueError) as error:
        issues.append(f"build identity: {error}")
    binaries = receipt.get("binaries")
    if type(binaries) is not dict or set(binaries) != set(FEATURES):
        issues.append("missing ordinary/audit binary identities")
        binaries = {}
    binary_hashes = [entry.get("sha256") for entry in binaries.values() if type(entry) is dict]
    if len(binary_hashes) == 2 and binary_hashes[0] == binary_hashes[1]:
        issues.append("ordinary and audit receipts cannot name the same artifact")
    for feature, flags in FEATURES.items():
        try:
            if type(binaries.get(feature)) is not dict or binaries[feature].get("features") != list(flags):
                raise ValueError("wrong Cargo features")
            binary = f"release/{feature}/flux" + (".exe" if system == "Windows" else "")
            sha = file_digest(artifact(directory, binary))
            version = read_log(directory, f"{feature}-version", "stdout").decode().strip()
            if (not version or read_log(directory, f"{feature}-version", "stderr")
                    or binaries[feature].get("sha256") != sha):
                raise ValueError("wrong binary digest or version output")
            expected_build = build_receipt(candidate, target, sha, version)
            if read_json(artifact(directory, f"{feature}-build.json")) != expected_build:
                raise ValueError("wrong Mensura-compatible build identity")
        except (OSError, ValueError) as error:
            issues.append(f"{feature} binary: {error}")
        for optimize in (0, 1):
            try:
                passed = read_log(directory, f"{feature}-tests-o{optimize}", "stdout").decode()
                passed = passed.replace("\r\n", "\n")
                for name in REQUIRED_TESTS:
                    if not re.search(r"^test (?:\S+::)?" + re.escape(name) + r" \.\.\. ok$", passed,
                                     re.MULTILINE):
                        issues.append(f"{feature}/o{optimize}: required test did not pass: {name}")
            except (OSError, ValueError) as error:
                issues.append(f"{feature}/o{optimize}: {error}")
            for probe in PROBES:
                for backend in ("hir", "vm"):
                    name = probe_id(feature, optimize, probe, backend)
                    try:
                        step = steps.get(name)
                        if type(step) is not dict:
                            raise ValueError("probe input evidence is missing")
                        expected_input = (
                            trusted_inputs.get(f"benchmarks/{probe.source}") if probe.source else None
                        )
                        if (step.get("source_sha256") != expected_input
                                or step.get("stdin_sha256") != hashlib.sha256(probe.stdin).hexdigest()):
                            raise ValueError("wrong executed source or stdin digest")
                        verify_probe(directory, name, feature, probe, backend, step.get("sidecar_sha256"))
                    except (OSError, ValueError) as error:
                        issues.append(f"{name}: {error}")
                if probe.route in ("phases", "profile"):
                    try:
                        metrics = ("work_units", "input_bytes", "output_bytes") if probe.route == "profile" else ("work_units",)
                        matched = [tuple(numerical_metric(read_log(
                            directory, probe_id(feature, optimize, probe, backend), "stderr"
                        ), key) for key in metrics) for backend in ("hir", "vm")]
                        if matched[0] != matched[1]:
                            raise ValueError(f"changed logical counters: {metrics}")
                    except (OSError, ValueError) as error:
                        issues.append(f"{feature}/o{optimize}/{probe.name}: {error}")
    return issues


class Collector:
    def __init__(self, directory):
        self.base = directory
        self.steps = {}
        for component in ("logs", "audit", "release"):
            (directory / component).mkdir(parents=True, exist_ok=True)

    def run(self, name, args, *, cwd=ROOT, extra=None, stdin=None, timeout=30):
        print(name, flush=True)
        env = environment(extra)
        try:
            result = subprocess.run(args, cwd=cwd, env=env, input=stdin, capture_output=True,
                                    timeout=timeout, check=False)
            parts, status, timed_out = (result.stdout, result.stderr), result.returncode, False
        except subprocess.TimeoutExpired as error:
            parts, status, timed_out = (error.stdout or b"", error.stderr or b""), None, True
        except OSError as error:
            parts, status, timed_out = (b"", str(error).encode()), None, False
        step = {"exit": status, "timeout": timed_out}
        for stream, content in zip(("stdout", "stderr"), parts):
            log = self.base / "logs" / f"{name}.{stream}"
            log.write_bytes(content)
            step[f"{stream}_sha256"] = file_digest(log)
        self.steps[name] = step
        return status, parts[0]


def collect(args):
    identity(args.candidate, args.run)
    base = args.out.resolve()
    base.mkdir(parents=True, exist_ok=False)
    machine = host_arch(platform.machine())
    system, expected_arch, target = PLATFORMS[args.platform]
    collector = Collector(base)
    receipt = {
        "schema": 1, "revision": args.candidate, "run": args.run, "platform": args.platform,
        "system": platform.system(), "architecture": machine, "kernel": platform.release(),
        "rust_toolchain": RUST, "target": target,
        "collector_sha256": file_digest(Path(__file__)), "steps": collector.steps,
        "binaries": {}, "measurements": pending(args.platform),
    }
    _code, sha = collector.run("git-head", ["git", "rev-parse", "--verify", "HEAD"])
    clean, _ = collector.run("git-clean", ["git", "diff-index", "--quiet", "HEAD", "--"])
    inputs = None
    try:
        if (sha.decode().strip() != args.candidate or clean != 0
                or (platform.system(), machine) != (system, expected_arch)):
            raise ValueError("candidate checkout or actual runner identity differs")
        inputs = candidate_inputs(ROOT, args.candidate)
        verify_worktree_inputs(ROOT, inputs)
        receipt["candidate_inputs"] = inputs
        code, compiler_name = collector.run("rustup-rustc", ["rustup", "which", "--toolchain", RUST, "rustc"])
        compiler = Path(compiler_name.decode().strip())
        if code != 0 or not compiler.is_absolute() or not compiler.is_file():
            raise ValueError("no exact Rust compiler resolved by rustup")
        _, rust = collector.run("rustc", [compiler, "-vV"])
        receipt["rust_commit"] = rust_identity(rust, target)
        cargo = ["cargo", f"+{RUST}"]
        compiler_env = {"RUSTC": str(compiler), "RUSTC_WRAPPER": "", "RUSTC_WORKSPACE_WRAPPER": ""}
        collector.run("cargo", cargo + ["--version"], extra=compiler_env)
        # Pass an explicit target and never copy from a target directory
        # another workflow, earlier attempt, or Cargo config could populate.
        target_dir = ROOT / "target" / f"concordia-{args.run}"
        target_dir.mkdir(parents=True, exist_ok=False)
        target_args = ["--target", target, "--target-dir", str(target_dir)]
        collector.run("receipt-tests", [sys.executable, "-B", "-m", "unittest", "discover",
                                        "-s", "tools", "-p", "test_concordia_v.py"], timeout=180)
        collector.run("fmt", cargo + ["fmt", "--all", "--", "--check"], timeout=180)
        for feature, flags in FEATURES.items():
            switches = ["--locked", "--no-default-features", *target_args]
            if flags:
                switches += ["--features", ",".join(flags)]
            collector.run(f"{feature}-clippy", cargo + ["clippy", "--all-targets", *switches,
                                                       "--", "-D", "warnings"],
                          extra=compiler_env, timeout=1800)
            for optimize in (0, 1):
                collector.run(f"{feature}-tests-o{optimize}",
                              cargo + ["test", "--all-targets", *switches],
                              extra={**compiler_env, "FLUX_OPTIMIZE": str(optimize)}, timeout=2400)
            status, _ = collector.run(f"{feature}-build", cargo + [
                "build", "--release", "--bin", "flux", *switches
            ], extra=compiler_env, timeout=2400)
            if status != 0:
                continue
            filename = "flux.exe" if system == "Windows" else "flux"
            binary = base / "release" / feature / filename
            binary.parent.mkdir()
            shutil.copy2(target_dir / target / "release" / filename, binary)
            _, version = collector.run(f"{feature}-version", [binary, "--version"])
            digest = file_digest(binary)
            receipt["binaries"][feature] = {"sha256": digest, "features": list(flags)}
            write_json(base / f"{feature}-build.json",
                       build_receipt(args.candidate, target, digest, version.decode().strip()))
            for optimize in (0, 1):
                for probe in PROBES:
                    for backend in ("hir", "vm"):
                        name = probe_id(feature, optimize, probe, backend)
                        with tempfile.TemporaryDirectory(prefix="flux-concordia-") as tmp:
                            work = Path(tmp)
                            cmd = [binary, "--backend", backend, *probe.argv]
                            source_sha = None
                            if probe.source:
                                path = f"benchmarks/{probe.source}"
                                source = work / "probe.flx"
                                shutil.copyfile(ROOT / path, source)
                                source_sha = file_digest(source)
                                if source_sha != inputs[path]:
                                    raise ValueError(f"probe input differs from Git: {path}")
                                (work / "cleanup").write_bytes(b"cleanup contents\n")
                                cmd.append(source)
                            sidecar = base / "audit" / f"{name}.jsonl"
                            collector.run(name, cmd, cwd=work, stdin=probe.stdin, extra={
                                "FLUX_OPTIMIZE": str(optimize), "NO_COLOR": "1",
                                "FLUX_MACHINA_METRICS": "1",
                                "FLUX_BACKEND_AUDIT": str(sidecar),
                                "FLUX_BACKEND_AUDIT_REFERENCE": "strict",
                            })
                            collector.steps[name]["source_sha256"] = source_sha
                            collector.steps[name]["stdin_sha256"] = hashlib.sha256(probe.stdin).hexdigest()
                            if sidecar.exists() or sidecar.is_symlink():
                                collector.steps[name]["sidecar_sha256"] = file_digest(sidecar)
            if file_digest(binary) != digest:
                raise ValueError(f"{feature} binary was changed during execution")
        verify_worktree_inputs(ROOT, inputs)
    except (OSError, ValueError) as error:
        receipt["collection_error"] = str(error)
    collector.run("git-head-final", ["git", "rev-parse", "--verify", "HEAD"])
    collector.run("git-clean-final", ["git", "diff-index", "--quiet", "HEAD", "--"])
    write_json(base / "platform.json", receipt)
    issues = verify_platform(base, args.platform, args.candidate, args.run, inputs)
    for computed in issues[:24]:
        print(f"{args.platform}: {computed}", file=sys.stderr)
    if len(issues) > 24:
        print(f"{args.platform}: {len(issues) - 24} further issues in collected evidence",
              file=sys.stderr)
    return int(bool(issues or receipt.get("collection_error")))


def platform_directory(root, platform_id, run):
    # Never reuse a runner artifact from an earlier re-run of this workflow.
    return root / f"concordia-{platform_id}-{run.rsplit('.', 1)[-1]}"


def summarize(directory, candidate, run, matrix_result, inputs):
    identity(candidate, run)
    report = {
        "schema": 1, "revision": candidate, "run": run, "matrix_result": matrix_result,
        "functional_closure": "not_evaluated", "release_qualification": "not_evaluated",
        "cutover_eligible": False, "platforms": {},
    }
    for platform_id in PLATFORMS:
        base = platform_directory(directory, platform_id, run)
        issues = verify_platform(base, platform_id, candidate, run, inputs)
        report["platforms"][platform_id] = {
            "checks": ("missing" if not (base / "platform.json").is_file()
                       else "failed" if issues else "valid"),
            "issues": issues, "measurements": pending(platform_id),
        }
    report["correctness_evidence_complete"] = (
        matrix_result == "success"
        and all(item["checks"] == "valid" for item in report["platforms"].values())
    )
    return report


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="mode", required=True)
    gather, verify = sub.add_parser("collect"), sub.add_parser("check")
    for command in (gather, verify):
        command.add_argument("--candidate", required=True)
        command.add_argument("--run", required=True)
        command.add_argument("--out", type=Path, required=True)
    gather.add_argument("--platform", choices=PLATFORMS, required=True)
    verify.add_argument("--from-dir", type=Path, required=True)
    verify.add_argument("--candidate-root", type=Path, required=True)
    verify.add_argument("--matrix-result", choices=("success", "failure", "cancelled", "skipped"),
                        required=True)
    args = parser.parse_args(argv)
    if args.mode == "collect":
        return collect(args)
    identity(args.candidate, args.run)
    try:
        inputs = candidate_inputs(args.candidate_root, args.candidate)
    except (OSError, ValueError) as error:
        # Write the fail-closed summary even if the reducer's checkout or
        # artifact download failed. No platform can qualify without inputs.
        inputs = None
        print(f"Candidate input identity unavailable: {error}", file=sys.stderr)
    report = summarize(args.from_dir, args.candidate, args.run, args.matrix_result, inputs)
    write_json(args.out, report)
    for label, result in report["platforms"].items():
        memory = result["measurements"]["peak_process_memory"]["status"]
        print(f"{label}: {result['checks']}; performance missing; platform memory {memory}")
    print("Release qualification not evaluated; no cutover approval issued.")
    # Infrastructure can succeed at collecting correctness evidence without
    # falsely claiming that B15–B18 measurements have been qualified.
    return int(not report["correctness_evidence_complete"])


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as error:
        sys.exit(f"Concordia blocked: {error}")
