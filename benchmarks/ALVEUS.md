# 0.97.01 Alveus: scratch-lease ownership proof

This first slice is a private, test-only seam. It changes no Flux source,
production kernel, logical work charge, or runtime budget. The index-sort
specimen provides a consumer of temporary slots without adding another sort
implementation to the runtime.

An execution may own one parked exact-width scratch buffer. Its retained
capacity is hard-capped at 64 KiB, or a lower caller ceiling. Checkout
transfers ownership, not a borrow of the pool. A miss can replace an idle
buffer, dropping its preceding lease before reserving new capacity.
Oversized buffers are one-shot. A reentrant execution cannot take or park
the enclosing budget's storage. Contents are dropped before returning a
buffer, outside any pool borrow; unwinding drops the allocation rather than
parking it. A caller can trim idle capacity explicitly.

Preflight checks the requested size and reserves it before calling Rust's
fallible allocator. If the vector reports additional capacity, that
capacity must also be admitted before the lease can be used. Both active
and parked capacity carry the existing reservation; there is no new
global allocator, accounting route, or hidden capacity pool.

```sh
cargo test --locked --lib resources::scratch
```

The tests compare stable index ordering, verify live and cumulative
charges, exercise simultaneous, reentrant and cross-ledger loans, and
check element destruction, resizing limits, oversized requests, failure
and unwinding. These are ownership and admission tests, not a throughput
or pool-hit-rate measurement.

Production integration still needs Pondus's explicit policy for the
difference between active logical admission and physically retained
capacity, plus one kernel-specific work/error/cancellation parity gate
and a measured allocation baseline. Broader pools, size classes,
arenas, and allocator changes are outside this slice.
