# Pondus 0.96.03: borrow the execution budget in numeric and text ordering

The private metered ordering function now requires a borrowed work account
from its only two callers. The checked scalar/lifted ordering path and the
stable permutation's first-key admission use the existing account already
owned by `Eval`. No TLS lookup or reference-count operation is needed at
this edge. Structural equality, the ambient ledger, and public execution
entry points are unchanged, including the earlier Pondus work.

Both regions compare already evaluated values synchronously. The lift's
internal cell callback is Rust code with no host or Flux re-entry. Sort
selectors have completed before admission; the key closures used during
admission only access stored values. Host re-entry still installs its own
run and restores the parent after returning. This change does not suspend
a borrowed account or change who is responsible for cancellation.

The existing first-key admission poll, byte/bit debit before ordering, and
the bulk logical sort allowance stay in place. Stable merge comparisons
remain unmetered on that existing allowance, not charged again. No fresh
ledger, prepayment, credit/refund, new poll, or diagnostic conversion is
introduced. Inline ordered comparisons that had zero variable-width work
continue to charge none.

The targeted regressions check atomic string and wide-integer debits,
explicit caller ownership, a real embedded writer re-entering before the
parent's text ordering, source-attributed tight work limits, and
deterministic cancellation in the lift and grading paths.

```sh
cargo test --locked --lib pondus_ordering
cargo test --locked --lib pondus_order_metered
cargo test --locked --test data pondus_
```

The removed lookups are a structural finding, not a throughput or
allocation improvement claim.
