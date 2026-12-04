#!/usr/bin/env python3
"""Independent exact reconciliation oracle; does not run or lex Flux."""
from pathlib import Path

# This hand-written input model is intentionally separate from either parser.
LEDGER = (
    (1, 800, 780), (2, 500, 540), (1, 300, 300),
    (2, 500, 490), (3, 900, 900), (None, 111, 100),
)
ACCOUNTS = ((2, "silver"), (1, "gold"), (1, "plus"), (None, "unknown"))

def vector(values):
    return "[" + " ".join(map(str, values)) + "]"

def product(*columns):
    return "(" + ", ".join(map(vector, columns)) + ")"

def reconciliation():
    # Deliberately enumerate pairs, not a hash dictionary: retain duplicate
    # right occurrences, and use the checked Optional equality contract.
    pairs = [(name, due, paid) for key, due, paid in LEDGER
             for other, name in ACCOUNTS if key == other]
    assert len(pairs) == 7
    rows = sorted(pairs, key=lambda row: row[1])  # Stable on equal dues.
    labels = tuple(dict.fromkeys(row[0] for row in rows))
    buckets = [tuple(row for row in rows if row[0] == label) for label in labels]
    gross = [sum(due for _, due, _ in bucket) for bucket in buckets]
    net = [sum(due - paid for _, due, paid in bucket) for bucket in buckets]
    counts = [len(bucket) for bucket in buckets]
    assert sum(net) == sum(due - paid for _, due, paid in rows)
    assert sum(counts) == len(pairs)
    return "\n".join([
        product(*zip(*rows)),
        product(labels, gross, net, counts),
        "approved",
        "posted",
        f"ok {sum(net)}",
        "rejected",
        "err not authorized",
        "",
    ])

if __name__ == "__main__":
    expected = (Path(__file__).resolve().parents[2] / "benchmarks/workloads/composite/expected/optional-reconciliation.stdout").read_text()
    actual = reconciliation()
    assert actual == expected, (actual, expected)
    print("Optional-key reconciliation: exact reference agrees")
