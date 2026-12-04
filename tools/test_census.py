"""Probatio VI census: source inventory and opt-in, reproducible measurements.

Source counts are never execution counts. Run ``--help`` for the two modes.
Only the Python standard library and (for --trace-exec) strace are required.
"""

import argparse
import ast
from collections import Counter
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tempfile
import time

from transitus_census import tokens

ROOT = Path(__file__).resolve().parents[1]


def dedicated(path):
    path = PurePosixPath(path)
    return (path.name in {"tests.rs", "test.rs"}
            or path.stem.endswith(("_tests", "_test"))
            or "tests" in path.parts[1:-1])


def python_test_source(path, body):
    path = PurePosixPath(path)
    if path.suffix != ".py" or not (path.name.startswith("test_") or path.stem.endswith("_test")):
        return False
    # A census utility named test_census.py is not itself an executable test
    # module. Require authored test functions/methods as well as a test filename.
    return any(isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.name.startswith("test_")
               for node in ast.walk(ast.parse(body)))


def sources(root, revision=None):
    """Read tracked files, optionally from an immutable Git tree."""
    args = (["ls-tree", "-rz", "--name-only", revision] if revision
            else ["ls-files", "--cached", "--others", "--exclude-standard", "-z"])
    names = subprocess.check_output(["git", *args], cwd=root).decode().split("\0")
    for name in sorted(set(filter(None, names))):
        if not name.startswith(("tests/", "src/", "tools/", "benchmarks/", "examples/")):
            continue
        if revision:
            body = subprocess.check_output(["git", "show", f"{revision}:{name}"], cwd=root)
        else:
            if not (root / name).is_file():
                continue
            body = (root / name).read_bytes()
        yield name, body


def rust_counts(body):
    """Lexical counts; strings/comments cannot create fake test attributes."""
    ts = tokens(body.decode())
    tests = sum(ts[i:i+4] == ["#", "[", "test", "]"] for i in range(len(ts)-3))
    inline = any(ts[i:i+7] == ["#", "[", "cfg", "(", "test", ")", "]"]
                 for i in range(len(ts)-6))
    calls = Counter()
    # These are source call sites, not invocations. Loops and nested helpers can
    # multiply execution; neither this inventory nor a function count predicts it.
    for i, token in enumerate(ts):
        if token in {"assert", "assert_eq", "assert_ne", "debug_assert", "debug_assert_eq", "debug_assert_ne"} and ts[i+1:i+2] == ["!"]:
            calls[token + "!"] += 1
        if token in {"output", "spawn", "status"} and ts[i-1:i] == ["."] and ts[i+1:i+2] == ["("]:
            calls[token] += 1
        if token in {"assert_script", "accepts", "accepts_canonical_script",
                     "canonical_execution_matrix", "assert_canonical_runtime_success",
                     "assert_canonical_runtime_fault", "with_script", "Fixture"}:
            if ts[i+1:i+2] == ["("] and ts[i-1:i] != ["fn"]:
                calls[token] += 1
            elif token == "Fixture" and ts[i+1:i+4] == [":", ":", "new"]:
                calls["Fixture::new"] += 1
            elif token == "Fixture" and ts[i+1:i+4] == [":", ":", "canonical"]:
                calls["Fixture::canonical"] += 1
    return tests, inline, dict(sorted(calls.items()))


def inventory(files):
    groups = {}
    entries = []
    example_sources = 0
    manifest = None
    for name, body in files:
        path = PurePosixPath(name)
        group = None
        if name.startswith("tests/") and path.suffix == ".rs":
            group = "integration/" + path.parts[1]
        elif name.startswith("src/") and path.suffix == ".rs":
            group = "src/dedicated" if dedicated(name) else "src/ordinary"
        elif name.startswith("tests/fixtures/"):
            group = "external_fixtures"
        elif name.startswith(("tools/", "benchmarks/")) and python_test_source(name, body):
            group = "python_tests"
        if name.startswith("examples/") and path.suffix == ".flx":
            example_sources += 1
        if name == "examples/manifest.json":
            manifest = json.loads(body)
        if not group:
            continue
        row = {"path": name, "bytes": len(body), "group": group}
        summary = groups.setdefault(group, {"files": 0, "bytes": 0, "test_attributes": 0,
                                            "assertion_macro_sites": 0})
        summary["files"] += 1
        summary["bytes"] += len(body)
        if path.suffix == ".rs":
            row["test_attributes"], row["has_cfg_test"], row["call_sites"] = rust_counts(body)
            summary["test_attributes"] += row["test_attributes"]
            summary["assertion_macro_sites"] += sum(count for call, count in row["call_sites"].items()
                                                    if call.endswith("!"))
        entries.append(row)
    example = {"source_files": example_sources}
    if manifest is not None:
        example.update(executable_entries=len(manifest),
                       overwrite_rerun_entries=sum("rerun" in x for x in manifest))
    return {
        "schema_version": 1,
        "kind": "static-source-inventory",
        "counting_rules": {
            "files": "revision: Git tree; working tree: tracked plus unignored untracked files, excluding deleted paths; bytes are exact raw byte lengths",
            "dedicated_src": "tests.rs, test.rs, *_tests.rs, *_test.rs or below a tests directory",
            "test_attributes": "lexical #[test] attributes, excluding strings/comments; not executed cases",
            "ordinary_src": "whole implementation-file bytes, NOT dedicated test bytes; has_cfg_test marks inline test candidates",
            "call_sites": "lexical helper/process call sites; NOT subprocess counts or fixture counts",
            "assertion_macro_sites": "lexical assert!/assert_eq!/assert_ne! and debug_assert variants; custom assertion helpers not expanded",
            "fixtures": "all tracked files below tests/fixtures, including README and data files; embedded literals not counted as fixtures",
            "python_tests": "test_*.py or *_test.py containing an authored test_* function/method; CLI census utility excluded",
        },
        "groups": dict(sorted(groups.items())),
        "examples": example,
        "files": entries,
    }


def successful_execs(trace):
    """Count completed successful execve calls, including resumed trace lines."""
    pending = {}
    counts = Counter()
    for line in trace.splitlines():
        start = re.match(r'\s*(\d+)\s+execve\("((?:\\.|[^"\\])*)"', line)
        if start:
            pid, name = start.groups()
            if "<unfinished ...>" in line:
                pending[pid] = name
            elif re.search(r"= 0\s*$", line):
                counts[name] += 1
        else:
            resumed = re.match(r"\s*(\d+)\s+<\.\.\. execve resumed>", line)
            if resumed and resumed[1] in pending:
                name = pending.pop(resumed[1])
                if re.search(r"= 0\s*$", line):
                    counts[name] += 1
    return dict(sorted(counts.items()))


def trace_summary(trace, diagnostics):
    counts = successful_execs(trace)
    errors = [line for line in diagnostics.splitlines() if line.startswith("strace:")]
    return {"successful_execve_by_path": counts,
            "trace_valid": bool(counts) and not errors,
            "trace_diagnostics": errors}


def repository_provenance(root, declared_revision=None):
    """Capture source identity without putting patches or file contents in receipts."""
    result = {"declared_revision": declared_revision, "git_revision": None,
              "working_tree_dirty": None, "declared_revision_matches_head": None}

    def git(*args):
        run = subprocess.run(["git", *args], cwd=root, stdout=subprocess.PIPE,
                             stderr=subprocess.DEVNULL, check=False)
        return run.stdout if run.returncode == 0 else None

    try:
        head = git("rev-parse", "--verify", "HEAD")
    except FileNotFoundError:
        return result
    if not head:
        return result
    result["git_revision"] = head.decode().strip()
    status = git("status", "--porcelain=v1", "-z", "--untracked-files=all")
    result["working_tree_dirty"] = bool(status) if status is not None else None
    diff = git("diff", "--binary", "HEAD", "--")
    if diff is not None:
        result["tracked_diff_sha256"] = hashlib.sha256(diff).hexdigest()
    names = git("ls-files", "--others", "--exclude-standard", "-z")
    if names is not None:
        digest = hashlib.sha256()
        count = 0
        for raw_name in sorted(filter(None, names.split(b"\0"))):
            name = os.fsdecode(raw_name)
            # Include the implementation and qualification sources, not local
            # build products, credentials, output logs or arbitrary hidden files.
            path = PurePosixPath(name)
            relevant = name.startswith(("src/", "tests/", "tools/", "benchmarks/", "examples/", "docs/", ".github/"))
            relevant |= name in {"Cargo.toml", "Cargo.lock", "build.rs", "TESTING.md"}
            if not relevant or path.suffix not in {".rs", ".py", ".flx", ".toml", ".lock", ".yml", ".yaml", ".md", ".json", ".tsv"}:
                continue
            file = root / name
            try:
                body = os.fsencode(os.readlink(file)) if file.is_symlink() else file.read_bytes()
            except FileNotFoundError:
                continue
            digest.update(raw_name + b"\0" + hashlib.sha256(body).digest())
            count += 1
        result["untracked_source_sha256"] = digest.hexdigest()
        result["untracked_source_files"] = count
    if declared_revision:
        resolved = git("rev-parse", "--verify", declared_revision + "^{commit}")
        result["declared_revision_matches_head"] = resolved == head if resolved else False
    return result


def measure(command, cwd, trace_exec=False, trace_seccomp_bpf=False):
    """Wait for this child, never reuse process-wide cumulative rusage."""
    if not hasattr(os, "wait4"):
        raise ValueError("measurement requires Unix wait4 (source census is portable)")
    with tempfile.TemporaryDirectory(prefix="flux-census-") as temp:
        output = Path(temp) / "output"
        trace = Path(temp) / "exec"
        invocation = (["strace", "-f", "-qq", "-s", "4096", "-e", "trace=execve", "-o", str(trace)]
                      + (["--seccomp-bpf"] if trace_seccomp_bpf else []) + ["--"]
                      if trace_exec else []) + command
        started = time.monotonic()
        with output.open("wb") as stream:
            child = subprocess.Popen(invocation, cwd=cwd, stdout=stream, stderr=subprocess.STDOUT)
            _, status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
        result = {
            "command": command,
            "exit_code": child.returncode,
            "wall_seconds": time.monotonic() - started,
            "peak_rss_kib": usage.ru_maxrss if sys.platform != "darwin" else usage.ru_maxrss / 1024,
            "user_seconds": usage.ru_utime,
            "system_seconds": usage.ru_stime,
        }
        diagnostics = output.read_text(errors="replace")
        if trace_exec:
            result.update(trace_summary(trace.read_text() if trace.exists() else "", diagnostics))
        return result, diagnostics


def write_report(report, output):
    rendered = json.dumps(report, indent=2, sort_keys=True) + "\n"
    if output:
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(rendered)
    else:
        print(rendered, end="")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    commands = parser.add_subparsers(dest="mode", required=True)
    census = commands.add_parser("source", help="inventory the working tree; use --revision for an immutable baseline")
    census.add_argument("--revision")
    census.add_argument("--output", type=Path)
    run = commands.add_parser("measure", help="run an explicitly supplied command and record actual costs")
    run.add_argument("--label", required=True, help="e.g. cold-build or warm-language")
    run.add_argument("--revision", help="caller-declared source revision, useful for archives without Git metadata")
    run.add_argument("--toolchain", help="caller-declared toolchain identity, e.g. output of rustc +1.85.0 --version")
    run.add_argument("--samples", type=int, default=1)
    run.add_argument("--trace-exec", action="store_true", help="count successful execve using strace; tracing affects timings")
    run.add_argument("--trace-seccomp-bpf", action="store_true", help="Linux only: ask strace to filter unrelated syscalls in the kernel; requires --trace-exec")
    run.add_argument("--libtest", action="store_true", help="discover a Rust test executable with --list, then time each test serially")
    run.add_argument("--output", type=Path)
    run.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args(argv)
    root = args.root.resolve()
    if args.mode == "source":
        report = inventory(sources(root, args.revision))
        report["revision"] = subprocess.check_output(
            ["git", "rev-parse", args.revision or "HEAD"], cwd=root, text=True).strip()
        report["tree"] = "revision" if args.revision else "working-tree-including-untracked-files"
    else:
        command = args.command[1:] if args.command[:1] == ["--"] else args.command
        if not command or args.samples < 1:
            parser.error("measure needs a command and --samples >= 1")
        if args.trace_seccomp_bpf and not args.trace_exec:
            parser.error("--trace-seccomp-bpf requires --trace-exec")
        if args.trace_seccomp_bpf and not sys.platform.startswith("linux"):
            parser.error("--trace-seccomp-bpf requires Linux")
        commands_to_run = [(None, command)]
        if args.libtest:
            listed = subprocess.check_output(command + ["--list", "--format", "terse"], cwd=root, text=True)
            names = [line[:-6] for line in listed.splitlines() if line.endswith(": test")]
            if not names:
                parser.error("--libtest found no tests; pass the test executable directly")
            commands_to_run = [(name, command + [name, "--exact", "--nocapture"]) for name in names]
        report = {"schema_version": 1, "kind": "measured-command-cost", "label": args.label,
                  "platform": sys.platform, "trace_exec": args.trace_exec,
                  "trace_seccomp_bpf": args.trace_seccomp_bpf,
                  "machine": dict(zip(("system", "node", "release", "version", "architecture"), os.uname())),
                  "working_directory": str(root),
                  "source": repository_provenance(root, args.revision),
                  "declared_toolchain": args.toolchain,
                  "runner_build_environment": {key: os.environ.get(key) for key in
                                               ("RUSTUP_TOOLCHAIN", "CARGO_TARGET_DIR", "RUSTFLAGS", "RUSTC_WRAPPER", "CARGO_BUILD_JOBS")},
                  "notes": ["peak_rss_kib is wait4's largest individual child-process RSS; not simultaneous process-tree memory",
                            "traced timings include strace overhead" if args.trace_exec else "timings are untraced",
                            "libtest mode is serial per-test process timing, including startup; ignored tests remain ignored"],
                  "measurements": []}
        failed = False
        for name, invocation in commands_to_run:
            for sample in range(args.samples):
                measurement, log = measure(invocation, root, args.trace_exec, args.trace_seccomp_bpf)
                measurement.update(sample=sample + 1, test=name)
                report["measurements"].append(measurement)
                # Preserve full diagnostics in the receipt; do not hide failed tests.
                measurement["output"] = log
                print(f"{args.label} {name or 'command'} sample {sample + 1}: "
                      f"{measurement['wall_seconds']:.3f}s, exit {measurement['exit_code']}", file=sys.stderr)
                failed |= measurement["exit_code"] != 0 or not measurement.get("trace_valid", True)
        write_report(report, args.output)
        return int(failed)
    write_report(report, args.output)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"test census: {error}", file=sys.stderr)
        sys.exit(1)
