# 0.97.04 Alveus: check the earlier grade-key admission

The previous gate considered scratch admission in the permutation, but
`arr.grade` acquires its key buffer even earlier. This increment shares
the existing reserve-then-select loop with a test. The live compiler and
evaluator still use the original tracked allocator; the test alone
passes a bounded, same-ledger idle-buffer reclaimer at that site.

The four-row deterministic specimen retains one eight-byte live loan.
Its cold cap is the key vector plus the two index buffers plus that loan.
Parking one byte more than the index buffers denies the **key** admission
before the first selector. Reclaiming the empty parked buffer at that
point restores the cold stable order, including equal keys, without
touching the live loan. A cap one byte below the key admission still
fails at the original grade span without evicting the cache or entering
a selector.

The test also checks selector order, cancellation, work exhaustion, and
a fatal selector failure, using test selectors at the original callback
boundary. It runs the actual key-staging and stable-permutation routines;
it does not claim that the full HIR call, shape or resource dispatch,
key-domain prevalidation, output rebuild, or other kernels have passed
with pooling. No production reclaim policy is installed. Earlier or
unrelated allocations, dynamic growth, host allocator failure, and
retention hit rates still need separate treatment before activation.

```sh
cargo test --locked --lib earlier_grade
```
