# 0.97.02 Alveus: the ordering admission gate

This test-only gate runs the production stable permutation kernel with a
cold ledger, a charged parked buffer, and the same buffer explicitly
trimmed. The backing is **not** lent to the production kernel, and the
sort, capability, and resource code paths are unchanged.

The observed boundary matters. At the exact baseline cap, a charged
parked buffer can reject either the identity allocation (already sorted)
or the merge scratch allocation (after the first inversion). Trimming
first restores the cold output, first failure, source attribution, and
exact trace of poll and comparison calls. Cases cover pre-admission
cancellation, cancellation before merge scratch admission and later
inside the merge, and a comparison failure competing with cancellation.
Every result path checks that index and merge leases are released. The
lower kernel does not bill logical work; the existing caller still bills
before entry. No cross-kernel or whole-program work equivalence is
asserted by these tests.

```sh
cargo test --locked --lib ordering_gate
```

Therefore a production reuse path must not simply keep its idle bytes
charged against later baseline admission. A follow-up must either prove
compatible reclaim/re-admission before the existing allocation checkpoint
or supply a separate retained-memory policy, then test the actual reuse
implementation against this gate. This increment does not enable
production reuse or claim allocation/throughput improvements.
