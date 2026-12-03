# Reditus (0.99.02): verified mixed return ownership

With the existing `FLUX_REGISTRUM=1` opt-in, a verified closed scalar action
may now call independently verified scalar user functions. The outer action
and its one bounded plain suspended block can both act as callers. A
non-tail call makes a continuation, and an ordinary tail transfer reuses
the inherited return owner. A forced block must complete its own return and
post-force checkpoint before the force expression can finish.

The mixed image admits only installed monomorphic scalar named callables
and the existing root/action forms. Shared startup still installs callable
shells. This change does not admit new eager global initializers, general
actions created or forced by ordinary calls, escaping closures, cross-image
calls, pending shaped returns or contextual action cursors. Unsupported
images use the previously available routes; an entered machine has no
fallback for an invalid transfer.

The image verifier independently rederives call targets, result types,
destination registers, authored operands, resume points and suspension
owners. Runtime obtains its return site from the current independently
verified image and callee, instead of trusting the produced value to tell
it where to return. The bounded force lease is ordered by its position in
the ordinary continuation stack and keeps the original action alive.
The original no-global inline root uses the same bounded register scratch;
the extended cohort uses tracked storage. HIR remains the default.

The witness in [reditus.flx](transitus/reditus.flx) calls a scalar function
in a root initializer, constructs an inert block, and forces it twice.
During each force the block uses both an ordinary direct and a non-tail
indirect call. The opted-in route exits with status 25, records one VM
entry, one suspended block construction, two block returns and zero
recursive HIR dispatch or root forcing. Rust tests also compare the
diagnostics at every insufficient logical-work budget, force cancellation
polls and forged targets, and run deep ordinary recursion within a forced
body on a 1 MiB native stack.

```sh
cargo test --locked --lib reditus
cargo test --locked --lib mixed_action_image
cargo test --locked --features backend-audit --test tooling backend_audit
python3 -B tools/transitus_census.py
python3 -B -m unittest discover -s tools -p test_transitus_census.py
```
