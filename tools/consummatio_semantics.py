#!/usr/bin/env python3
"""Generate typed Flux compositions and preserve differential counterexamples.

This is T.D.06 evidence collection, not a production cutover verdict.  It
reuses the Transitus audit and resource profile protocols.  An equal refusal,
missing audit, timeout or invalid generated program never counts as a pass.
"""

import argparse
import base64
from dataclasses import dataclass, replace
from hashlib import sha256
import json
import math
import os
from pathlib import Path
import random
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "benchmarks" / "qualification"))
sys.path.insert(0, str(ROOT / "benchmarks"))
from harness.protocol import (LIMITS, RESOURCE_KEYS, read_build_receipt, read_profile,  # noqa: E402
                             runtime_environment)
from transitus import (MAX_AUDIT_BYTES, ORACLE, REFERENCE_BOUNDARY, REFERENCE_MODE,  # noqa: E402
                       REFERENCE_REFUSALS, read_audit, unsupported_breakdown, validate_reference_trace)

SCHEMA = "flux-consummatio-semantics-v1"
GENERATOR_VERSION = 1
RUST_COMMIT = "4d91de4e48198da2e33413efdcd9cd2cc0c46688"
NUMERIC = ("z", "d", "r")
TYPES = (*NUMERIC, "b", "[z]", "?z")
FAMILIES = ("value", "repeated-force", "division-failure", "exact-limit")
UNQUALIFIED = (
    "Historical pinned HIR oracle: use the separate existing Transitus oracle gate.",
    "Embedding cancellation and host-grant changes: use the existing Rust host tests.",
    "Historical failure charges: the pinned CLI exposes profile counters only on success.",
    "Physical resource limits and RSS: this compares logical work and I/O only.",
    "Full language coverage: this bounded typed grammar is not an exhaustive HIR proof.",
)


@dataclass(frozen=True)
class Expr:
    """Small, closed typed grammar; constructor checks survive shrinking."""

    op: str
    ty: str
    args: tuple = ()
    text: str = ""

    def __post_init__(self):
        args = self.args
        types = tuple(arg.ty for arg in args)
        valid = {
            "literal": not args and self.ty in TYPES and bool(self.text),
            "binary": self.ty in NUMERIC and types == (self.ty, self.ty)
            and self.text in ("+", "-", "*"),
            "compare": self.ty == "b" and len(types) == 2 and types[0] == types[1]
            and types[0] in NUMERIC and self.text in ("=", "<"),
            "if": types == ("b", self.ty, self.ty),
            "first": len(types) == 2 and types[0] == self.ty,
            "field": types == (self.ty, "b"),
            "sequence": self.ty == "[z]" and all(ty == "z" for ty in types),
            "closure-call": self.ty == "z" and types == ("z", "z"),
            "map": self.ty == "[z]" and types == ("z", "[z]"),
            "fold": self.ty == "z" and types == ("z", "[z]"),
            "some": self.ty == "?z" and types == ("z",),
            "unwrap": self.ty == "z" and types == ("?z",),
        }.get(self.op, False)
        if not valid:
            raise ValueError(f"ill-typed expression {self.op}: {self.ty} <- {types}")

    def render(self):
        args = [arg.render() for arg in self.args]
        if self.op == "literal":
            return self.text
        if self.op in ("binary", "compare"):
            return f"({self.text} {args[0]} {args[1]})"
        if self.op == "if":
            return f"(? {args[0]} {args[1]} {args[2]})"
        if self.op == "first":
            return f"(.1 ({args[0]}, {args[1]}))"
        if self.op == "field":
            return f"(.item .{{item := {args[0]}, flag := {args[1]}}})"
        if self.op == "sequence":
            # Annotation avoids ambiguity for the empty sequence.
            return "[" + " ".join(args) + "]" if args else "empty"
        if self.op == "closure-call":
            return f"(@ (factory {args[0]}) {args[1]})"
        if self.op == "map":
            return f"(@: (factory {args[0]}) {args[1]})"
        if self.op == "fold":
            return f"(/: digits {args[0]} {args[1]})"
        if self.op == "some":
            return f"(?1 {args[0]})"
        if self.op == "unwrap":
            return f"(unwrap {args[0]})"
        raise AssertionError(self.op)

    def walk(self):
        yield self
        for arg in self.args:
            yield from arg.walk()

    def size(self):
        return sum(1 for _ in self.walk())


def literal(ty, rng=None):
    choices = {
        "z": ("0z", "1z", "-1z", "7z", "8z"),
        "b": ("0b", "1b"),
        "d": ("0.00d", "2.30d", "2.300d", "-1.20d", "1.0d"),
        "r": ("0r", "-0r", "0.5r", "-1.25r", "2r"),
        "[z]": ("empty",),
        "?z": ("absent",),
    }
    if ty not in choices:
        raise ValueError(f"unsupported grammar type: {ty}")
    return Expr("literal", ty, text=rng.choice(choices[ty]) if rng else choices[ty][0])


def expression(rng, ty, depth):
    if depth == 0 or rng.randrange(5) == 0:
        return literal(ty, rng)
    options = ["if", "first", "field"]
    if ty in NUMERIC:
        options.append("binary")
    if ty == "z":
        options.extend(("closure-call", "fold", "unwrap"))
    elif ty == "b":
        options.append("compare")
    elif ty == "[z]":
        options.extend(("sequence", "map"))
    elif ty == "?z":
        options.append("some")
    op = rng.choice(options)
    child = lambda kind: expression(rng, kind, depth - 1)
    if op == "if":
        return Expr(op, ty, (child("b"), child(ty), child(ty)))
    if op in ("first", "field"):
        return Expr(op, ty, (child(ty), child("b")))
    if op == "binary":
        return Expr(op, ty, (child(ty), child(ty)), rng.choice(("+", "-", "*")))
    if op == "compare":
        numeric = rng.choice(NUMERIC)
        return Expr(op, ty, (child(numeric), child(numeric)), rng.choice(("=", "<")))
    if op == "closure-call":
        return Expr(op, ty, (child("z"), child("z")))
    if op in ("map", "fold"):
        return Expr(op, ty, (child("z"), child("[z]")))
    if op == "sequence":
        return Expr(op, ty, tuple(child("z") for _ in range(rng.randrange(4))))
    if op == "some":
        return Expr(op, ty, (child("z"),))
    if op == "unwrap":
        return Expr(op, ty, (child("?z"),))
    raise AssertionError(op)


@dataclass(frozen=True)
class Program:
    name: str
    family: str
    expr: Expr

    def source(self):
        nodes = tuple(self.expr.walk())
        ops = {node.op for node in nodes}
        headers = []
        if any(node.ty == "[z]" for node in nodes):
            headers.append("empty:[z] := []")
        if any(node.ty == "?z" for node in nodes):
            headers.append("absent:?z := ?0")
        if {"closure-call", "map"} & ops:
            headers.append("factory(bias:z):z -> z := \\x -> + (* x x) bias")
        if "fold" in ops:
            headers.append("digits(a:z):z -> z := \\x -> + (* 10z a) x")
        if "unwrap" in ops:
            headers.append("unwrap(x:?z):z := ?= x =>\n    ?0 : 0z\n    ?1 item : item")
        expr = self.expr.render()
        if self.family == "division-failure":
            expr = f"(// {expr} 0z)"
        elif self.family == "exact-limit":
            expr = f"(* (* 8z 8z) {expr})"
        if self.family == "repeated-force":
            body = [
                "!^ =>", '    ! print "begin"', "    step := ! =>",
                '        seen := ! print "forced"', f"        {expr}",
                "    first := ! step", "    second := ! step",
                "    ! print (first, second)", '    ! print "end"',
            ]
        else:
            body = ["!^ =>", '    ! print "begin"', f"    ! print {expr}", '    ! print "end"']
        return "\n".join((*headers, *body, ""))

    def limits(self):
        return {"FLUX_MAX_EXACT_BITS": "6"} if self.family == "exact-limit" else {}


def corpus(seed, count, depth):
    rng = random.Random(seed)
    for index in range(count):
        family = FAMILIES[index % len(FAMILIES)]
        ty = TYPES[(index // len(FAMILIES)) % len(TYPES)] if family == "value" else "z"
        yield Program(f"seed-{seed}-case-{index:04}", family, expression(rng, ty, depth))


def shrinks(expr):
    """Strictly smaller, type-preserving candidates, in deterministic order."""
    candidates = [literal(expr.ty), *(arg for arg in expr.args if arg.ty == expr.ty)]
    for index, arg in enumerate(expr.args):
        for replacement in shrinks(arg):
            children = (*expr.args[:index], replacement, *expr.args[index + 1:])
            candidates.append(replace(expr, args=children))
    seen = {expr}
    for candidate in candidates:
        if candidate not in seen and (candidate.size(), len(candidate.render())) < (
                expr.size(), len(expr.render())):
            seen.add(candidate)
            yield candidate


def minimize(program, reproduces, budget):
    current = program
    attempts = 0
    changed = True
    while changed and attempts < budget:
        changed = False
        for expr in shrinks(current.expr):
            if attempts >= budget:
                break
            candidate = replace(current, expr=expr)
            attempts += 1
            if reproduces(candidate):
                current, changed = candidate, True
                break
    return current, attempts


def encoded(data):
    return base64.b64encode(data).decode("ascii")


def digest(path):
    with path.open("rb") as stream:
        return __import__("hashlib").file_digest(stream, "sha256").hexdigest()


def checkout_identity(exclude):
    """Bind engineering runs to dirty sources too, without implying a release build."""
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=ROOT, timeout=30)
    revision = git("rev-parse", "HEAD").decode("ascii").strip()
    tracked = set(git("ls-files", "--cached", "-z").split(b"\0"))
    paths = git("ls-files", "--cached", "--others", "--exclude-standard", "-z").split(b"\0")
    hashes = []
    untracked = False
    for raw in sorted(set(paths) - {b""}):
        name = os.fsdecode(raw)
        path = ROOT / name
        if path.resolve().is_relative_to(exclude):
            continue
        untracked |= raw not in tracked
        hashes.append((name, digest(path) if path.is_file() else "missing"))
    contents = json.dumps(hashes, ensure_ascii=True, separators=(",", ":")).encode("ascii")
    return {"revision": revision, "worktree_dirty": untracked or bool(git("diff", "--name-only", "HEAD", "-z")),
            "source_snapshot_sha256": sha256(contents).hexdigest(), "source_files": len(hashes)}


def invoke(binary, backend, route, source, directory, policy, limits, timeout):
    proof = directory / f"{backend}-{route}.jsonl"
    if proof.exists():
        proof.unlink()
    env = runtime_environment(policy, {**LIMITS, **limits})
    env.update(FLUX_BACKEND_AUDIT=str(proof), FLUX_BACKEND_AUDIT_TRACE_LIMIT="256",
               FLUX_BACKEND_AUDIT_REFERENCE="strict" if backend == "vm" else "observe")
    command = [str(binary), "--backend", backend, *(() if route == "cli" else (route,)), source.name]
    try:
        result = subprocess.run(command, cwd=directory, env=env, input=b"", capture_output=True,
                                timeout=timeout)
    except subprocess.TimeoutExpired as error:
        return {"command": command, "timeout": True, "stdout_base64": encoded(error.stdout or b""),
                "stderr_base64": encoded(error.stderr or b"")}
    observation = {
        "command": command, "status": result.returncode, "stdout_base64": encoded(result.stdout),
        "stderr_base64": encoded(result.stderr),
    }
    try:
        rows = read_audit(proof, route, (), strict=backend == "vm", include_records=True)["records"]
        row, = rows
        unsupported_breakdown(row, required=True)
        if backend == "hir" and (
                row["backend"] != "hir" or row.get(REFERENCE_MODE) != "observe"
                or type(row.get(REFERENCE_BOUNDARY)) is not int or row[REFERENCE_BOUNDARY] <= 0
                or row.get(REFERENCE_REFUSALS) != 0
                or any(row[key] for key in ("image_entries", "vm_instructions",
                                            "hir_fallback_entries", "unsupported_entries"))):
            raise ValueError("HIR oracle did not independently execute through HIR")
        validate_reference_trace(row, require_complete=backend == "vm")
        observation["audit"] = row
    except ValueError as error:
        observation["audit_error"] = str(error)
        if proof.is_file() and not proof.is_symlink():
            with proof.open("rb") as stream:
                raw = stream.read(MAX_AUDIT_BYTES + 1)
            observation["audit_base64"] = encoded(raw[:MAX_AUDIT_BYTES])
            observation["audit_capture_truncated"] = len(raw) > MAX_AUDIT_BYTES
        # Separate failed ownership from absent/unusable proof. Reuse the
        # bounded, duplicate-key/schema/counter validator; error text is not
        # evidence that a forbidden route actually executed.
        try:
            observed, = read_audit(proof, route, (), strict=False, include_records=True)["records"]
            unsupported_breakdown(observed, required=True)
            observation["observed_audit"] = observed
            forbidden = (("hir_eval_entries", "hir_root_action_entries", "hir_fallback_entries",
                          "unsupported_entries", REFERENCE_BOUNDARY, REFERENCE_REFUSALS)
                         if backend == "vm" else
                         ("image_entries", "vm_instructions", "hir_fallback_entries",
                          "unsupported_entries", REFERENCE_REFUSALS))
            observation["audit_violation"] = any(type(observed.get(key)) is int
                                                  and observed[key] > 0 for key in forbidden)
        except ValueError:
            pass
    if route == "profile" and result.returncode == 0:
        try:
            observation["profile"] = read_profile(result.stderr)
        except ValueError as error:
            observation["profile_error"] = str(error)
    return observation


def invoke_historical(binary, route, source, directory, policy, limits, timeout):
    """The pinned HIR tree predates backend selection and runtime audits."""
    command = [str(binary), *(() if route == "cli" else (route,)), source.name]
    env = runtime_environment(policy, {**LIMITS, **limits})
    try:
        result = subprocess.run(command, cwd=directory, env=env, input=b"", capture_output=True,
                                timeout=timeout)
    except subprocess.TimeoutExpired as error:
        return {"command": command, "timeout": True, "stdout_base64": encoded(error.stdout or b""),
                "stderr_base64": encoded(error.stderr or b"")}
    observation = {"command": command, "status": result.returncode,
                   "stdout_base64": encoded(result.stdout), "stderr_base64": encoded(result.stderr)}
    if route == "profile" and result.returncode == 0:
        try:
            observation["profile"] = read_profile(result.stderr)
        except ValueError as error:
            observation["profile_error"] = str(error)
    return observation


def historical_identity(binary, receipt, candidate_hash):
    binary = binary.resolve(strict=True)
    receipt = receipt.resolve(strict=True)
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise ValueError("historical binary must be executable")
    binary_hash = digest(binary)
    if binary_hash == candidate_hash:
        raise ValueError("historical oracle and candidate must be different artifacts")
    build = read_build_receipt(receipt, binary_hash)
    if (build["revision"] != ORACLE or build["profile"] != "release"
            or not build["locked"] or not build["clean"] or build.get("cargo_features") != []
            or not build["rustc_vv"].startswith("rustc 1.85.0 ")
            or "\nrelease: 1.85.0\n" not in build["rustc_vv"] + "\n"
            or f"\ncommit-hash: {RUST_COMMIT}\n" not in build["rustc_vv"] + "\n"
            or not build["cargo_version"].startswith("cargo 1.85.0 ")):
        raise ValueError("historical oracle requires the exact pinned revision, clean locked release, Rust 1.85.0 and no features")
    # Reject non-JSON numbers hidden in optional receipt fields too.
    json.dumps(build, allow_nan=False)
    return {"binary": binary, "receipt": receipt, "binary_sha256": binary_hash,
            "build_receipt_sha256": digest(receipt), "build": build}


def historical_comparison(observations):
    issues = []
    for route in ("cli", "profile"):
        current, old = (observations[backend][route] for backend in ("hir", "historical"))
        if any(row.get("timeout") for row in (current, old)):
            issues.append(f"historical:{route}:timeout")
            continue
        for key in ("status", "stdout_base64"):
            if current[key] != old[key]:
                issues.append(f"historical:{route}:{key}")
        if route == "cli" or current["status"] != 0 or old["status"] != 0:
            if current["stderr_base64"] != old["stderr_base64"]:
                issues.append(f"historical:{route}:diagnostics")
        elif any("profile" not in row for row in (current, old)):
            issues.append("historical:profile:missing-logical-counters")
        else:
            for key in RESOURCE_KEYS:
                if current["profile"][key] != old["profile"][key]:
                    issues.append(f"historical:profile:{key}")
    cli, prof = (observations["historical"][kind] for kind in ("cli", "profile"))
    if not cli.get("timeout") and not prof.get("timeout") and (
            cli["status"], cli["stdout_base64"]) != (prof["status"], prof["stdout_base64"]):
        issues.append("historical:profile-changed-execution")
    return issues


def audited_charges(observation):
    charges = observation.get("audit", {}).get("logical_charges")
    if (type(charges) is dict and set(charges) == set(RESOURCE_KEYS)
            and all(type(n) is int and n >= 0 for n in charges.values())):
        return charges
    return None


def compare(observations):
    issues = []
    for route in ("cli", "profile"):
        hir, vm = (observations[backend][route] for backend in ("hir", "vm"))
        if any(row.get("timeout") for row in (hir, vm)):
            issues.append(f"{route}:timeout")
            continue
        # Identical refusals or missing audit data never constitute equivalence.
        if any("audit_error" in row for row in (hir, vm)):
            issues.append(f"{route}:ownership")
        charges = [audited_charges(row) for row in (hir, vm)]
        if any(charge is None for charge in charges):
            issues.append(f"{route}:audit:missing-logical-counters")
        else:
            for key in RESOURCE_KEYS:
                if charges[0][key] != charges[1][key]:
                    issues.append(f"{route}:audit:{key}")
        for key in ("status", "stdout_base64"):
            if hir[key] != vm[key]:
                issues.append(f"{route}:{key}")
        if route == "cli" or hir["status"] != 0 or vm["status"] != 0:
            if hir["stderr_base64"] != vm["stderr_base64"]:
                issues.append(f"{route}:diagnostics")
        else:
            profiles = [row.get("profile") for row in (hir, vm)]
            if any(profile is None for profile in profiles):
                issues.append("profile:missing-logical-counters")
            else:
                for key in RESOURCE_KEYS:
                    if profiles[0][key] != profiles[1][key]:
                        issues.append(f"profile:{key}")
            for backend, profile, charge in zip(("hir", "vm"), profiles, charges):
                if profile is not None and charge is not None:
                    for key in RESOURCE_KEYS:
                        if profile[key] != charge[key]:
                            issues.append(f"{backend}:profile:audit:{key}")
    for backend in ("hir", "vm"):
        cli, prof = (observations[backend][kind] for kind in ("cli", "profile"))
        if cli.get("timeout") or prof.get("timeout"):
            continue
        if (cli["status"], cli["stdout_base64"]) != (prof["status"], prof["stdout_base64"]):
            issues.append(f"{backend}:profile-changed-execution")
        cli_charge, prof_charge = audited_charges(cli), audited_charges(prof)
        if cli_charge is not None and prof_charge is not None:
            for key in RESOURCE_KEYS:
                if cli_charge[key] != prof_charge[key]:
                    issues.append(f"{backend}:profile-changed-{key}")
    return issues


def evaluate(binary, program, policy, work, timeout, historical=None):
    with TemporaryDirectory(prefix="flux-consummatio-semantic-") as temp:
        directory = Path(temp)
        source = directory / "counterexample.flx"
        source.write_text(program.source(), encoding="utf-8")
        limits = program.limits()
        if work is not None:
            limits["FLUX_MAX_WORK"] = str(work)
        admitted = subprocess.run([str(binary), "check", source.name], cwd=directory,
                                  env=runtime_environment(policy, LIMITS), input=b"", capture_output=True,
                                  timeout=timeout)
        if admitted.returncode or admitted.stdout or admitted.stderr:
            return {"status": "unqualified", "issues": ["generator:invalid-program"],
                    "admission": {"status": admitted.returncode,
                                  "stdout_base64": encoded(admitted.stdout),
                                  "stderr_base64": encoded(admitted.stderr)}}
        observations = {
            backend: {route: invoke(binary, backend, route, source, directory, policy, limits, timeout)
                      for route in ("cli", "profile")}
            for backend in ("hir", "vm")
        }
        issues = compare(observations)
        historical_admission = None
        if historical is not None:
            try:
                old_check = subprocess.run([str(historical["binary"]), "check", source.name],
                                           cwd=directory, env=runtime_environment(policy, LIMITS),
                                           input=b"", capture_output=True, timeout=timeout)
            except subprocess.TimeoutExpired as error:
                historical_admission = {"timeout": True, "stdout_base64": encoded(error.stdout or b""),
                                        "stderr_base64": encoded(error.stderr or b"")}
                issues.append("historical:admission-timeout")
            else:
                historical_admission = {"status": old_check.returncode,
                                        "stdout_base64": encoded(old_check.stdout),
                                        "stderr_base64": encoded(old_check.stderr)}
                if old_check.returncode or old_check.stdout or old_check.stderr:
                    issues.append("historical:unsupported-input")
                else:
                    observations["historical"] = {
                        route: invoke_historical(historical["binary"], route, source, directory,
                                                 policy, limits, timeout)
                        for route in ("cli", "profile")
                    }
                    issues.extend(historical_comparison(observations))
        hir = observations["hir"]["cli"]
        if work is None and not hir.get("timeout"):
            stderr = base64.b64decode(hir["stderr_base64"])
            expected = {"division-failure": b"division by zero", "exact-limit": b"bit limit"}.get(program.family)
            if ((expected is None and hir["status"] != 0)
                    or (expected is not None and (hir["status"] == 0 or expected not in stderr))):
                issues.append("oracle:unexpected-result")
        gaps = []
        known_ownership_failure = False
        for backend, routes in observations.items():
            for route, row in routes.items():
                known_ownership_failure |= bool(row.get("audit_violation"))
                if row.get("timeout"):
                    gaps.append(f"{backend}:{route}:timeout")
                if "audit_error" in row and not row.get("audit_violation"):
                    gaps.append(f"{backend}:{route}:audit")
                if route == "profile" and row.get("status") == 0 and "profile" not in row:
                    gaps.append(f"{backend}:profile:logical-counters")
        gaps.extend(issue for issue in issues if issue.endswith((
            "unexpected-result", "unsupported-input", "admission-timeout", "missing-logical-counters",
        )))
        observed_difference = any(not issue.endswith(("ownership", "missing-logical-counters", "timeout",
                                                     "unexpected-result", "unsupported-input")) for issue in issues)
        status = ("fail" if known_ownership_failure or observed_difference else
                  "unqualified" if issues or gaps else "pass")
        return {"status": status, "issues": issues, "observations": observations,
                "evidence_status": "unqualified" if gaps else "complete", "unqualified_evidence": gaps,
                **({"historical_admission": historical_admission} if historical is not None else {})}


def write_json(path, data):
    path.write_text(json.dumps(data, indent=2, allow_nan=False) + "\n", encoding="utf-8")


def parser():
    result = argparse.ArgumentParser(description=__doc__)
    result.add_argument("--binary", type=Path, help="backend-audit candidate; required unless --generate-only")
    result.add_argument("--historical-binary", type=Path, help="optional exact pinned historical HIR release")
    result.add_argument("--historical-build-receipt", type=Path, help="flux-ferrum-build-v1 receipt for historical binary")
    result.add_argument("--out", type=Path, required=True, help="new evidence directory")
    result.add_argument("--seed", type=int, default=130013)
    result.add_argument("--cases", type=int, default=48)
    result.add_argument("--depth", type=int, default=3)
    result.add_argument("--work-cutoffs", type=int, nargs="*", default=[8, 32])
    result.add_argument("--shrink-steps", type=int, default=30)
    result.add_argument("--timeout", type=float, default=20)
    result.add_argument("--generate-only", action="store_true")
    return result


def main(argv=None):
    arguments = parser()
    args = arguments.parse_args(argv)
    if (not 1 <= args.cases <= 10000 or not 0 <= args.depth <= 5 or args.shrink_steps < 0
            or not math.isfinite(args.timeout) or args.timeout <= 0
            or any(cutoff <= 0 for cutoff in args.work_cutoffs)):
        arguments.error("cases 1..10000, depth 0..5, nonnegative shrink steps and positive limits required")
    if not args.generate_only and args.binary is None:
        arguments.error("--binary is required unless --generate-only")
    if bool(args.historical_binary) != bool(args.historical_build_receipt):
        arguments.error("supply both --historical-binary and --historical-build-receipt")
    if args.out.exists():
        arguments.error("--out must be a new directory; preserve previous evidence")
    try:
        binary = args.binary.resolve(strict=True) if args.binary else None
    except OSError as error:
        arguments.error(str(error))
    if binary and (not binary.is_file() or not os.access(binary, os.X_OK)):
        arguments.error("--binary must be an executable regular file")
    binary_hash = digest(binary) if binary else None
    historical = None
    if args.historical_binary:
        try:
            historical = historical_identity(args.historical_binary, args.historical_build_receipt, binary_hash)
        except (OSError, ValueError) as error:
            arguments.error(str(error))
    args.out.mkdir(parents=True)
    fixture_dir, failures = args.out / "corpus", args.out / "failures"
    fixture_dir.mkdir()
    failures.mkdir()
    checkout = checkout_identity(args.out.resolve())
    report = {"schema": SCHEMA, "generator_version": GENERATOR_VERSION, "seed": args.seed,
              "depth": args.depth, "requested_cases": args.cases, "binary_sha256": binary_hash,
              "collector_sha256": digest(Path(__file__)), "checkout_before": checkout,
              "policies": [0, 1], "work_cutoffs": [None, *dict.fromkeys(args.work_cutoffs)],
              "unqualified_dimensions": UNQUALIFIED, "release_qualification": False, "rows": []}
    if historical is not None:
        report["historical_oracle"] = {
            key: str(value) if isinstance(value, Path) else value for key, value in historical.items()}
        report["historical_contract"] = {"generator_version": GENERATOR_VERSION,
                                          "declared_later_semantics": [],
                                          "discrepancies": "named unresolved differences; no normalization or automatic semantic waiver"}
        report["unqualified_dimensions"] = UNQUALIFIED[1:]
    try:
        for program in corpus(args.seed, args.cases, args.depth):
            raw = program.source().encode("utf-8")
            fixture = fixture_dir / f"{program.name}.flx"
            fixture.write_bytes(raw)
            if args.generate_only:
                report["rows"].append({"case": program.name, "family": program.family,
                                       "source_sha256": sha256(raw).hexdigest(), "status": "not-run"})
                continue
            for policy in (0, 1):
                for work in report["work_cutoffs"]:
                    result = evaluate(binary, program, policy, work, args.timeout, historical)
                    row = {"case": program.name, "family": program.family, "policy": policy,
                           "work_cutoff": work, "source_sha256": sha256(raw).hexdigest(), **result}
                    report["rows"].append(row)
                    if result["status"] == "fail":
                        signature = tuple(result["issues"])
                        def reproduces(candidate):
                            observation = evaluate(binary, candidate, policy, work, args.timeout, historical)
                            return observation["status"] == "fail" and tuple(observation["issues"]) == signature
                        minimized, attempts = minimize(program, reproduces, args.shrink_steps)
                        minimized_result = evaluate(binary, minimized, policy, work, args.timeout, historical)
                        confirmed = (minimized_result["status"] == "fail"
                                     and tuple(minimized_result["issues"]) == signature)
                        row["reproduction_confirmed"] = confirmed
                        if not confirmed:
                            row["status"] = "unqualified"
                            row["reduction_reason"] = "final reduced counterexample did not reproduce the original signature"
                        stem = f"{program.name}-o{policy}-work-{work or 'default'}"
                        source = failures / f"{stem}.flx"
                        source.write_text(minimized.source(), encoding="utf-8")
                        write_json(failures / f"{stem}.json", {
                            "schema": "flux-consummatio-counterexample-v1", "binary_sha256": binary_hash,
                            "historical_oracle": report.get("historical_oracle"),
                            "original_source_sha256": sha256(raw).hexdigest(),
                            "minimized_source_sha256": digest(source), "policy": policy,
                            "limits": {**program.limits(), **({"FLUX_MAX_WORK": str(work)} if work else {})},
                            "shrink_attempts": attempts, "original_nodes": program.expr.size(),
                            "minimized_nodes": minimized.expr.size(), "original": result,
                            "minimized": minimized_result, "reproduction_confirmed": confirmed,
                        })
                        row["counterexample"] = f"failures/{stem}.flx"
                    write_json(args.out / "summary.json", report)
    except (OSError, ValueError, subprocess.SubprocessError, KeyboardInterrupt) as error:
        report["interruption"] = f"{type(error).__name__}: {error}"
    try:
        changed = binary is not None and digest(binary) != binary_hash
        historical_changed = historical is not None and (
            digest(historical["binary"]) != historical["binary_sha256"]
            or digest(historical["receipt"]) != historical["build_receipt_sha256"])
        report["checkout_after"] = checkout_identity(args.out.resolve())
        source_changed = report["checkout_after"] != checkout
    except OSError as error:
        changed, source_changed, historical_changed = True, True, True
        report["identity_error"] = str(error)
    statuses = [row["status"] for row in report["rows"]]
    report["status"] = ("not-run" if args.generate_only else "unqualified"
                        if changed or historical_changed or source_changed or "interruption" in report or len(statuses) != args.cases * 2 * len(report["work_cutoffs"])
                        else "fail" if "fail" in statuses else "unqualified"
                        if "unqualified" in statuses else "pass")
    report["binary_changed"] = changed
    report["source_changed"] = source_changed
    report["historical_changed"] = historical_changed
    if historical is not None:
        unsupported = sorted({row["case"] for row in report["rows"]
                              if "historical:unsupported-input" in row.get("issues", ())})
        supported = sorted({row["case"] for row in report["rows"]
                            if "historical" in row.get("observations", {})})
        incomplete = (args.generate_only or changed or historical_changed or source_changed or "interruption" in report
                      or len(statuses) != args.cases * 2 * len(report["work_cutoffs"])
                      or any("historical" not in row.get("observations", {}) for row in report["rows"]))
        history_issues = [issue for row in report["rows"] for issue in row.get("issues", ())
                          if issue.startswith("historical:")]
        current_oracle = [observation for row in report["rows"]
                          for observation in row.get("observations", {}).get("hir", {}).values()]
        oracle_failed = any(row.get("audit_violation") for row in current_oracle)
        oracle_gap = any("audit_error" in row and not row.get("audit_violation") for row in current_oracle)
        history_status = ("not-run" if args.generate_only else "unqualified" if incomplete
                          or oracle_gap or any(issue.endswith(("timeout", "missing-logical-counters")) for issue in history_issues)
                          else "fail" if history_issues or oracle_failed else "pass")
        if oracle_failed:
            history_issues.append("current-hir:ownership")
        report["historical_supported_subset"] = {"status": history_status, "supported_cases": supported,
                                                 "unsupported_cases": unsupported, "issues": sorted(set(history_issues))}
        if history_status in ("not-run", "unqualified"):
            report["unqualified_dimensions"] = (*UNQUALIFIED[1:],
                "Historical selected-subset comparisons are incomplete; see historical_supported_subset and raw admissions.")
    write_json(args.out / "summary.json", report)
    print(f"{report['status']}: {len(report['rows'])} observations; {args.out / 'summary.json'}")
    return 0 if report["status"] in ("pass", "not-run") else 1


if __name__ == "__main__":
    raise SystemExit(main())
