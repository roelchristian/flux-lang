# Impulsus II early slice: exact native unary callbacks

Native demand previously copied both structural halves of a unary
signature into each callback packet, even for a closed user body that
would not consume a type packet. When the live immutable closure exactly
agrees with the checked signature (including any specialized signature),
explicit VM execution retains the same closure through the packet and
borrows its descriptor to install the unary argument. Each request uses
the backend captured by its evaluator, including resumed native demands;
Preview keeps the existing owned packet.

This slice is limited to exact, unbound, unary user callbacks with closed
evidence, no open row, no shape contract, and a checked body in the same
image with no contextual-capture bridge. The generic packet remains for
all other candidates; it still enforces the historical admission checks.

The borrowed path retains the ordinary application tick, native stack
check, fresh checked lexical frame, source span, argument-slot admission,
frame-free calculation and VM continuation/return ownership. It does not
elide a callback or replay the producer. Inline scalar values already did
not require an owned argument vector. The new path removes the owned
input/output type copies and any `Fun.instance` copy for the proven cohort,
not the callback's lexical frame allocation.

Focused verification for the integrating tree:

```sh
cargo test --locked --features backend-audit --lib borrowed_native_unary
cargo test --locked --features backend-audit --lib native_demand::cross_tests
cargo test --locked --features backend-audit --lib query_demand::tests
```

The compound Window witness checks the number of type bundles alongside
the usual outputs, logical work, callback return and publication counts.
The nested query/stream/fold witness compares HIR, explicit VM, and
Preview on control checkpoints and authored fault order. The token test
also verifies Preview retains owned types for the exact same live closure. This
source change makes no timing, RSS or production qualification claim.
