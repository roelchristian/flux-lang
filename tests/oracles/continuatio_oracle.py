#!/usr/bin/env python3
"""Run authored Continuatio fixtures against the reference and opt-in modes."""

import argparse
from dataclasses import dataclass
from pathlib import Path

from oracle_fixture import ROOT, process_env, run_fixture


@dataclass(frozen=True)
class Case:
    name: str
    stdout: str
    status: int = 0
    contains: tuple = ()
    absent: tuple = ()
    stdin: str = ""


def ordered_digits(seed, values):
    for value in values:
        seed = 10 * seed + value
    return seed


def finalization_trace():
    observations = ["suspended"]
    for succeeds, cleaned in ((True, True), (False, True), (True, False), (False, False),
                               (False, False)):
        observations += ["work", "cleanup"]
        if succeeds:
            observations.append("ok 19" if cleaned else "err cleanup_failed 11")
        else:
            observations.append("err primary_failed primary" if cleaned
                                else "err both_failed primary err 11")
    return "\n".join(observations) + "\n"


FIXTURES = ROOT / "tests/fixtures/effects/continuatio"
QUALIFICATION = ROOT / "benchmarks/qualification/transitus"
QUALIFICATION_CASES = {"finalization", "fold", "fold_first_failure", "fold_second_failure",
                       "ordered", "provenance"}
CASES = (
    Case("ordered", "(one, ?1 two)\n(empty, exact, false prefix, two true, other)\n",
         stdin="one\ntwo\n"),
    Case("boundaries", "(ok 20, ok 11)\n"),
    Case("recover_fatal", "before\n", 1, ("recover_fatal.flx:5:5:", "division by zero"),
         ("uncaught operational failure",)),
    Case("match_scalar", "(7, 10, 18)\n"),
    Case("match_guard", "9\n"),
    Case("match_guard_failure", "before\n0\n"),
    Case("provenance", "before\n", 1, ("provenance.flx:5:", "uncaught operational failure",
                                      "seed_failure 23", "provenance.flx:8:5: propagated",
                                      "provenance.flx:13:9: propagated")),
    Case("finalization", finalization_trace()),
    Case("fatal_finalization", "before\nwork\n", 1,
         ("fatal_finalization.flx:5:", "division by zero"), ("uncaught operational failure",)),
    Case("fold", f"({ordered_digits(0, range(1, 7))}, {ordered_digits(77, ())})\n"),
    Case("fold_tail_root", "before\n11\n"),
    Case("fold_tail_captured", "before\n17\n"),
    Case("fold_first_failure", "before\n", 1,
         ("fold_first_failure.flx:2:16:", "division by zero")),
    Case("fold_second_failure", "before\n", 1,
         ("fold_second_failure.flx:3:12:", "division by zero")),
)
CASE_BY_NAME = {case.name: case for case in CASES}
BASE_ENV = process_env({"NO_COLOR": "1"})


def run(binary, case, mode, optimize, registrum, **settings):
    env = dict(BASE_ENV, FLUX_OPTIMIZE=str(optimize), FLUX_REGISTRUM=str(registrum), **settings)
    fixture = (QUALIFICATION if case.name in QUALIFICATION_CASES else FIXTURES) / (case.name + ".flx")
    result = run_fixture(binary, fixture, mode=mode, input=case.stdin, encoding="utf-8",
                         env=env, cwd=fixture.parent, timeout=45, check=False)
    return result.returncode, result.stdout, result.stderr


def expect(condition, message, details):
    if not condition:
        raise AssertionError(f"{message}: {details}")


def check_case(case, result, label, *, metrics=False):
    status, stdout, stderr = result
    expect((status, stdout) == (case.status, case.stdout), label, result)
    expect(all(needle in stderr for needle in case.contains), label, result)
    expect(not any(needle in stderr for needle in case.absent), label, result)
    if case.status == 0 and not metrics:
        expect(not stderr, label, stderr)


def metric_rows(stderr):
    rows = {}
    for line in stderr.splitlines():
        key, tab, value = line.partition("\t")
        if tab and value.isdecimal():
            rows[key] = int(value)
    return rows


def metrics(binary, case, optimize, registrum):
    result = run(binary, case, "phases", optimize, registrum,
                 FLUX_EXECUTION_METRICS="1", FLUX_MACHINA_METRICS="1")
    check_case(case, result, f"{case.name} phases reg={registrum} opt={optimize}", metrics=True)
    return metric_rows(result[2])


def verify_binary(reference, candidate):
    count = 0
    for case in CASES:
        for optimize in (0, 1):
            modes = ("", "run-hir")
            for mode in modes:
                expected = run(reference, case, mode, optimize, 0)
                check_case(case, expected, f"{case.name} reference {mode} opt={optimize}")
                count += 1
                for registrum in (0, 1):
                    actual = run(candidate, case, mode, optimize, registrum)
                    label = f"{case.name} {mode or 'default'} opt={optimize} reg={registrum}"
                    expect(actual == expected, label, (expected, actual))
                    count += 1
    return count


def require_vm(binary, *, fold_only=False, full_control=False):
    required = {
        "match_scalar": {"vm_match_selected": (3, 3)},
        "boundaries": {"vm_recover_selected": (1, 1)},
        "fold": {"vm_fold_callback_resumes": (12, 12),
                 "vm_fold_callback_vm_returns": (6, 6)},
    }
    if full_control:
        required["boundaries"]["vm_typed_raise_caught"] = (1, None)
        required["finalization"] = {"vm_suspend_created": (1, None),
                                     "vm_suspended_body_entered": (1, None)}
    for case, counters in required.items():
        if fold_only and case != "fold":
            continue
        for opt in (0, 1):
            reference = metrics(binary, CASE_BY_NAME[case], opt, 0)
            candidate = metrics(binary, CASE_BY_NAME[case], opt, 1)
            for key, (minimum, maximum) in counters.items():
                expect(reference.get(key, 0) == 0, f"{case}: reference {key}", reference)
                amount = candidate.get(key, 0)
                expect(amount >= minimum and (maximum is None or amount <= maximum),
                       f"{case}: candidate did not execute required VM path {key}", candidate)


def sweep_work(reference, candidate):
    tested = 0
    case = CASE_BY_NAME["fold"]
    for opt in (0, 1):
        result = metrics(reference, case, opt, 0)
        measured = result.get("work_units", 0)
        expect(1 < measured < 500, "fold logical-work measure missing or unreasonable", result)
        for budget in range(1, measured + 2):
            limit = {"FLUX_MAX_WORK": str(budget)}
            expected = run(reference, case, "", opt, 0, **limit)
            actual = run(candidate, case, "", opt, 1, **limit)
            expect(actual == expected, f"fold opt={opt} work={budget}", (expected, actual))
            tested += 1
    return tested


def check_resource_boundaries(reference, candidate):
    folds = ("fold", "fold_first_failure", "fold_second_failure")
    matches = ("match_guard", "match_guard_failure")
    tails = ("fold_tail_root", "fold_tail_captured")
    targeted = {
        ("fold_tail_root", 0, 4): ":4:24:",
        ("fold_tail_root", 1, 4): ":4:24:",
        ("fold_tail_captured", 0, 6): ":6:11:",
    }
    count = 0
    for opt in (0, 1):
        for names, limit, domain in ((folds + matches, "FLUX_MAX_EXACT_BITS", range(1, 22)),
                                     (tails, "FLUX_MAX_FRAMES", range(2, 13))):
            for name in names:
                case = CASE_BY_NAME[name]
                for cap in domain:
                    settings = {limit: str(cap)}
                    # Pin identical capture/slot allocation policies when
                    # comparing physical frame caps across the two backends.
                    oracle = candidate if limit == "FLUX_MAX_FRAMES" else reference
                    expected = run(oracle, case, "", opt, 0, **settings)
                    actual = run(candidate, case, "", opt, 1, **settings)
                    label = f"{name} opt={opt} {limit}={cap}"
                    expect(actual == expected, label, (expected, actual))
                    if limit == "FLUX_MAX_FRAMES" and (name, opt, cap) in targeted:
                        status, stdout, stderr = actual
                        span = targeted[(name, opt, cap)]
                        expect((status, stdout) == (1, "before\n")
                               and span in stderr and "live lexical frame limit" in stderr,
                               label, actual)
                    if limit == "FLUX_MAX_EXACT_BITS" and cap == 6:
                        if name == "match_guard":
                            expect(actual == (0, "9\n", ""), label, actual)
                        if name == "match_guard_failure":
                            expect(actual[0:2] == (1, "before\n")
                                   and ":2:12:" in actual[2], label, actual)
                    count += 1
    return count


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=lambda path: Path(path).resolve())
    parser.add_argument("--reference", type=lambda path: Path(path).resolve(),
                        help="optional pinned old binary; default is the candidate with VM disabled")
    parser.add_argument("--require-vm", action="store_true",
                        help="require live fold, match and typed recovery-arm entries")
    parser.add_argument("--require-full-control", action="store_true",
                        help="also require direct VM typed recovery and suspension; expansion gate")
    parser.add_argument("--require-fold", action="store_true",
                        help="staged gate: require only the live native-fold and its VM returns")
    parser.add_argument("--sweep-work", action="store_true",
                        help="also check fold parity at all budgets through measured logical work")
    parser.add_argument("--sweep-resources", action="store_true",
                        help="compare exact-bit and lexical-frame failure boundaries")
    args = parser.parse_args()
    reference = args.reference or args.binary
    parity = verify_binary(reference, args.binary)
    budget = sweep_work(reference, args.binary) if args.sweep_work else 0
    resources = check_resource_boundaries(reference, args.binary) if args.sweep_resources else 0
    if args.require_vm or args.require_fold or args.require_full_control:
        require_vm(args.binary, fold_only=args.require_fold and not args.require_vm
                   and not args.require_full_control, full_control=args.require_full_control)
    attribution = ("verified for full control" if args.require_full_control else
                   "verified for fold, match and recovery" if args.require_vm else
                   "verified for fold only" if args.require_fold else "not checked")
    print(f"{parity} executions, {budget} work and {resources} resource comparisons; "
          f"parity passed; Continuatio VM attribution {attribution}")


if __name__ == "__main__":
    main()
