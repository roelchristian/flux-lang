# 0.97.03 Alveus: conditional reclamation at an admission site

This proof is test-only. It requests a real tracked native vector using
the existing reserve and allocation path. If the request approaches its
memory limit, the helper may drop its one **empty parked backing** before
asking for the full reservation. It does so only if that exact request
would otherwise be denied, the idle lease belongs to the current ledger,
and releasing it covers the entire shortfall. It never credits live
loans, borrows another execution's idle slots, or retries an operation.
Requests that already fit the ledger, still exceed it after eviction,
or overflow the requested size do not evict the cache. An otherwise
eligible eviction does not guarantee that the host allocator succeeds;
the proof does not restore a discarded empty buffer on host failure.

At a 64-byte cap, an outstanding 16-byte loan and eight parked bytes
reject a 48-byte request without reclamation. The proof evicts just the
eight parked bytes and admits all 48, preserving the original loan's
payload and address while the two active buffers account for all 64
bytes. A 49-byte request still fails with the standard memory diagnostic
and leaves the idle reservation intact. A nested budget cannot reclaim
these enclosing bytes.

The third test exercises the original order at a candidate integration
boundary: a cancellation check in the caller runs **before** reclamation
or admission, so cancelled allocation never sheds the idle charge. The
previous ordering gate runs the real sort; this new proof does not
inject callbacks into that kernel or claim that its full behavior has
already been preserved under reuse.

```sh
cargo test --locked --lib admission_gate
```

This scheme recovers logical admission for an exact-width vector, not
RSS or throughput. Tracking high-water and cumulative reservations may
differ because the cache previously existed. Future production work
still needs an explicit owner and selected eviction sites that preserve
failure/execution order, coverage of any earlier admission (including
key extraction), bounded physical retention and a measured hit-rate.
There is no globally reclaimable allocator, growth hook, or production
pooling in this change.
