#!/usr/bin/env python3
"""Reproduce and attribute the four Transitus blockers, not a cutover receipt."""

from argparse import ArgumentParser
from collections import Counter
from pathlib import Path
from tempfile import TemporaryDirectory
import json

from common import process_env, sha256
from transitus import BENCH, fingerprint, process, read_audit, validate_reference_trace

MIN = "probatio_v/"
REFUSAL = b"strict backend audit refused reference evaluator re-entry"
ARCHIVE = "probatio-v-archive"
INITIUM = "post-initium"
CASES = (
    ("query", "nucleus_ii/ready-in-query.flx", (37, 37), b"before\n[{id := 1}]\nafter\n"),
    ("query-min", MIN + "query-min.flx", (28, 28), b"[{id := 1}]\n"),
    ("traversal", "traversatio_v/owned-contextual.flx", (42, 42),
     b"?1 []\n?1 [2 4]\n?0\nok []\nok [2 4]\nerr 44\n"),
    ("traversal-min", MIN + "traversal-min.flx", (18, 18), b"?0\nerr 44\n"),
    ("staged", "nucleus_ii/staged-once.flx", (29, 27), b"staged input\narray [3 2] [0 -0 -1 -3 2 4]\n"),
    ("staged-min", MIN + "staged-min.flx", (25, 23), b"staged input\narray [2 1] [0 -2]\n"),
    ("opaque", MIN + "opaque.flx", (18, 18), b"before\n"),
    ("opaque-min", MIN + "opaque-min.flx", (17, 17), b"before\n"),
)


# Only startup ownership changes these archived cases. Keep their original
# counts above so the reviewed historical binary remains reproducible.
INITIUM_COUNTS = {
    "query": ((16, 16), 3),
    "query-min": ((8, 8), 3),
    "staged": ((28, 26), 1),
    "staged-min": ((24, 22), 1),
}
STARTUP_WITNESSES = (
    "initializers_entered", "initializers_returned", "initializers_published",
)


def summarize(entries):
    origins = Counter()
    for e in entries:
        if e["refused"]:
            boundary = "vm_to_hir_refused"
        elif e["owner"] == "vm":
            boundary = "vm_to_hir_observed"
        elif e["delegate"] is None:
            boundary = "hir_reference"
        elif e["hir_dispatches"]:
            boundary = "hir_dispatch_then_vm"
        else:
            boundary = "hir_to_vm"
        origins[(e["stage"], e["phase"], e["origin"], boundary)] += 1
    return [
        {"stage": stage, "phase": phase, "origin": origin, "boundary": boundary, "count": count}
        for (stage, phase, origin, boundary), count in sorted(origins.items())
    ]


def expected_witnesses(profile, name, optimize, row, entries):
    paths = row["paths"]
    owned = INITIUM_COUNTS.get(name) if profile == INITIUM else None
    if owned is not None:
        _, publications = owned
        startup = row.get("startup", {})
        if any(startup.get(key) != publications for key in STARTUP_WITNESSES):
            raise ValueError(f"expected {publications} verified initializer entries/returns/publications")
        if any(entry["stage"] == "eager_initialization" for entry in entries):
            raise ValueError("verified startup unexpectedly entered the reference evaluator")
        if row["backend"] != "mixed" or row["hir_root_action_entries"] != 1:
            raise ValueError("verified startup must not claim the reference-owned action root")
    if name.startswith("query"):
        expected = {"query_owned": 1, "stream_owned": 1, "seeded_fold_published": 1,
                    "ready_packed_committed": optimize, "ready_packed_replayed": 0}
    elif name.startswith("traversal"):
        total = 6 if name == "traversal" else 2
        callbacks = 8 if name == "traversal" else 4
        expected = {"sequence_traversal_owned": total, "traversal_published": total,
                    "traversal_callback_returned": callbacks}
    elif name.startswith("staged"):
        expected = {"ready_packed_committed": 0, "ready_packed_replayed": 0}
        expected_image, expected_decline = (1, 0) if owned else (0, 1)
        if (row["image_entries"], row["unsupported_entries"]) != (expected_image, expected_decline):
            raise ValueError("staged numerical workload differs from the selected ownership profile")
    else:
        expected = {"stream_vm_native_dispatch": 1}
    if any(paths.get(key) != value for key, value in expected.items()):
        raise ValueError(f"expected {expected}, observed { {key: paths.get(key) for key in expected} }")


def reproduce(binary, profile, name, path, count, stdout, optimize, sidecar):
    settings = {"FLUX_OPTIMIZE": str(optimize), "FLUX_REGISTRUM": "1", "NO_COLOR": "1",
                "FLUX_BACKEND_AUDIT_REFERENCE": "strict"}
    source = str(BENCH / path)
    baseline = process(binary, (source,), process_env({
        **settings, "FLUX_BACKEND_AUDIT": str(sidecar.with_suffix(".baseline.jsonl")),
    }))
    traced = process(binary, (source,), process_env({
        **settings, "FLUX_BACKEND_AUDIT": str(sidecar), "FLUX_BACKEND_AUDIT_TRACE_LIMIT": "256",
    }))
    if fingerprint(baseline) != fingerprint(traced):
        raise ValueError("attribution changed stdout, stderr or status")
    opaque = name.startswith("opaque")
    if (traced.stdout != stdout or traced.returncode != int(opaque)
            or (REFUSAL not in traced.stderr if opaque else bool(traced.stderr))):
        raise ValueError(f"execution failed golden check: {fingerprint(traced)!r}")
    [row] = read_audit(sidecar, "cli", (), strict=False, include_records=True)["records"]
    [baseline_row] = read_audit(sidecar.with_suffix(".baseline.jsonl"), "cli", (),
                                strict=False, include_records=True)["records"]
    entries = validate_reference_trace(row)
    if {key: val for key, val in row.items() if key != "reference_trace"} != baseline_row:
        raise ValueError("attribution changed the existing audit receipt")
    if len(entries) != count or row["reference_reentries_refused"] != int(opaque):
        raise ValueError(f"expected {count} entries/{int(opaque)} refusals, "
                         f"got {len(entries)}/{row['reference_reentries_refused']}")
    expected_witnesses(profile, name, optimize, row, entries)
    if opaque:
        [refused] = [e for e in entries if e["refused"]]
        machine = refused.get("machine") or {}
        if (refused["origin"], refused["phase"], machine.get("instruction")) != (
                "stream.unary", "callback_execution", "stream.collect"):
            raise ValueError("refusal did not identify the callback at the draining native instruction")
    return {"case": name, "source": path, "optimize": optimize, "status": traced.returncode,
            "stdout": traced.stdout.decode(), "diagnostic": traced.stderr.decode(),
            "attribution": summarize(entries), "audit": row}


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="Flux CLI built with --features backend-audit")
    parser.add_argument("--profile", choices=(ARCHIVE, INITIUM), required=True,
                        help="check the pinned Probatio V archive or the post-Initium ownership profile")
    parser.add_argument("--json", type=Path, help="also retain the trace of every individual entry")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    records = []
    with TemporaryDirectory(prefix="flux-probatio-v-") as tmp:
        for name, path, archived_counts, stdout in CASES:
            counts = (INITIUM_COUNTS[name][0]
                      if args.profile == INITIUM and name in INITIUM_COUNTS else archived_counts)
            for optimize in (0, 1):
                label = f"{args.profile}/{name} optimized={optimize}"
                try:
                    record = reproduce(binary, args.profile, name, path, counts[optimize], stdout,
                                       optimize, Path(tmp) / f"{name}-{optimize}.jsonl")
                except ValueError as error:
                    parser.exit(1, f"{label}: {error}\n")
                records.append(record)
                print(f"{label}: {counts[optimize]} entries, "
                      f"{record['audit']['reference_reentries_refused']} refusals")
                for entry in record["attribution"]:
                    print("  {count:>2} {stage}/{phase} {origin} {boundary}".format(**entry))
    if args.json:
        args.json.write_text(json.dumps({"profile": args.profile, "binary_sha256": sha256(binary),
                                        "cases": records}, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
