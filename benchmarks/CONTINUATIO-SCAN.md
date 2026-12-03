# 0.98.09 Continuatio: seeded sequence prefix custody

This increment shares strict seeded scan output storage between the reference
sequence reducer and the existing split-phase callback cursor. No new
operator, dispatcher, or executable site is introduced. The VM's existing
seeded-fold output remains zero-sized; strict scans still use their reference
callback route.

A scan admits exactly `len + 1` tracked slots before its first reducer
application and writes the seed into the prefix. An element is appended only
after the accumulator and element applications both succeed and the existing
per-element scope settles. The final immutable sequence adopts that same
backing and reservation. An empty scan publishes a singleton seed, and a
failed or cancelled reducer drops any unpublished prefix. No new work debit,
cancellation poll, demand point, or stage-specific diagnostic is added.

```sh
cargo test --locked --lib continuatio
cargo test --locked --test data continuatio
```

Unit tests exercise the real staged cursor's prefix lease at either callback
stage. Integration tests check authored scans, output extent and order,
work-budget failures, and source-attributed failures from both curried
applications. These do not claim that a scan callback returns through the
VM, or that this covers dense arrays or lazy streams.

An eventual scan executable site must verify the exact callback/input/seed
identities, declared first and second result types, and consuming activation
and return destination before entering the actual callback dispatcher. It
should reuse the current fold driver and the verified continuation ABI,
not add a parallel scan interpreter. Effectful callbacks and deferred
traversal remain outside this closed sequence increment.
