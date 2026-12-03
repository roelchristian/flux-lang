# Pondus 0.96.02: scoped work-budget equivalence gate

This test-only checkpoint is independent of 0.96.01 print staging. It uses
the existing run-owned work account through the callback-free structural
equality kernel. There is no new ledger, budget reservation, credit or replay.
Native kernel rollback, host re-entry in an active comparison, and a
production performance optimization are outside the scope of this checkpoint.

## What the gate observes

* The direct dictionary comparison uses one authored-order record-key probe.
  Generic and borrowed record-key comparison have the same charge schedule:
  zero at the root, 1 at the candidate, 2 for the label, 4 for a 129-byte
  UTF-8 text child, and 1 for the associated value only if the key matches.
  Every cutoff proves a failed debit does not spend the remaining balance.
* A retained meter and ordinary ambient debit update the same counter. A
  nested resource scope can exhaust its own counter without spending the
  outer counter or restoring a stale snapshot, including after Rust unwind.
  The cross-scope meter
  checks direct debit ownership, not a suspendable callback protocol.
* A controlled walk tests polls at the zero-cost root and the 256th child.
  Cancellation at the latter checkpoint takes precedence over an insufficient
  allowance there, but cannot supersede work exhaustion on the previous
  child. Sufficient allowance with no cancellation still visits the end.
* An ordinary prepared Flux script sweeps every fuel cap through successful
  execution under both optimization policies. It compares status, output
  already committed before failure, error class and exact source span.
  The in-kernel probes above give the independent expected charge order;
  policy-to-policy agreement alone does not certify that order.

Run with Rust 1.85 and the usual locked dependencies:

```sh
cargo test --locked --lib pondus_
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
```

This verifies a concrete kernel boundary, not other kernels or allocator
traffic. A later scoped-work optimization must preserve these checkpoints
and separately establish that entry and exit cannot cross host, callbacks,
replay or a different execution owner. No batching or reduced
cancellation polling is enabled here.
