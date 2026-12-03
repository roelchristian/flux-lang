# 0.98.08 Actio: return through the existing action cursor

The ordinary reference driver still executes the same prepared Flux program.
Inside a contextual action, the existing single interpreter advances its
tracked pending stack until it either finishes or yields an ordinary action.
The driver forces that action through the existing guarded executor and
consumes the pending return only after the force completes. No new dispatcher,
loader, host adapter, action capability, or opt-in backend scope is installed.

- The original action-plan entry scope stays active while the leaf runs.
  The force turn and return turn each retain their own existing work debit
  and poll. The nested force uses the existing pre/post-force checks and
  current run's host grant; this is not a second authored `!` instruction.
- The pending token holds the existing stack, allocations, and force-site
  provenance. A fatal leaf drops the token and never advances a later
  continuation or callback. An ordinary `Result` failure remains a value;
  the existing selected policy determines whether to pass it to a callback
  or stop. Host-acquired resources still release in their original host scope.
- `tests/data/actio.rs` observes injected file acquisition/release and output
  across two actual action leaves, changed grants and replay, typed operational
  failure, cancellation during read or write, and output admission. It does
  not claim async I/O, VM ownership of action plans, arbitrary user cleanup
  after cancellation, or reduction in physical stack usage.

```sh
cargo test --locked --test data actio::
cargo test --locked --test data contextus_actions::
```

`python3 -B benchmarks/actio_check.py REFERENCE CANDIDATE` compares two
matching builds on nested ordinary actions and every logical work allowance
through a small force sequence. Build both with the same debug or release
profile: the native stack canary compares observable admission and diagnostic
span, not a portable number of activations or a physical stack-size claim.

A future VM driver must verify the exact force site, returning activation,
caller resume point, destination contract and nesting budget before it can
consume one of these returns. The narrow opt-in root and host-leaf proofs in
PR #257 are not sufficient for ordinary calls, action bodies and native
continuations to share a single stack.
