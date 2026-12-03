# 0.99.06 Exceptio II: semantic oracle before lowering

These four bounded scripts and the Rust differential module establish
the behavior of admitted typed control before moving ownership to the
VM. Run against a reference or candidate with the Rust 1.85 toolchain:

```sh
cargo build --locked --lib
rustc --edition=2021 --test -D warnings \
  -L dependency=target/debug/deps \
  --extern flux_lang=target/debug/libflux_lang.rlib \
  tests/data/exceptio_control.rs -o /tmp/flux-exceptio-control
/tmp/flux-exceptio-control
```

At integration, register the module alongside the existing Exceptio
tests in `tests/data/main.rs`; do not add a separate Cargo test target.

| Fixture | Independent expectation |
|---|---|
| `pattern_tail.flx` | The rejected tuple pattern may tentatively bind a sequence suffix, but may not charge or run that arm. The selected arm binds its own suffix and prints 8. Comparing to a wildcard rest in the rejected pattern detects work charged for prematurely materializing its binding. |
| `success_restore.flx` | A successful Result supplies 42 without evaluating the prejudicial division in the error arm. |
| `replaced_raise.flx` | A typed failure is transferred through a nested lexical boundary, recovered, then replaced with a newly authored raise. The committed output is `before`; the primary span is the new raise and the only related spans are its two later propagations. |
| `fatal_payload.flx` | Division by zero during construction of a raised payload remains fatal at the authored operand. There is neither a user failure origin nor a recovery/resume or propagated-here note; only earlier output remains. |

Each case compares the complete diagnostic, output and status under
both optimizer policies and with Registrum disabled/enabled. Sweeping
from a one-unit budget to the expected terminal state catches moved
ticks, different fatal precedence, and changed output prefixes. The
untaken-arm test compares logical work, not physical allocation.
These semantics tests establish no VM ownership by themselves.

## Lowering dependencies

On the Reditus checkpoint, `execution.rs::eval_noncall` still owns
`Match`, general `Recover`, `Fallible`, `Raise` and `Propagate`.
`executable/lower.rs` may compile an arm's body and the special
`RecoverScalarResult` tail; a positive selected-body event does not
mean the VM selected that arm or handled a lexical failure transfer.

- **Match:** T.03 must expose a verifier-checked expression/block entry
  and local activation layout for the scrutinee, selected arm and its
  lexical bindings. Keep first-match ordering and authored pattern
  ticks. A candidate plan may reuse the native structural matcher,
  but the VM must choose/check the arm edge and commit bindings only
  after its complete pattern succeeds. In particular, a failed arm's
  sequence rest is a tentative view descriptor, not a materialized
  sequence. Preserve charged materialization and cancellation on the
  selected path.
- **Recover:** T.03 needs to build and carry general checked structural
  values, including nominal payloads, across local/block entries.
  Check the Result type and error constructor coverage independently,
  unwrap success without installing an arm or binding, and install
  exactly the selected error payload's locals on failure.
- **Lexical failure:** extend T.02's ordinary/force return ownership
  with a checked fallible-boundary continuation tied to a lexical
  `BoundaryId`, a live scope/activation and the correct result type.
  T.03 must provide executable block entry/step/return and lexical
  installation for that continuation, including nested blocks. Only
  a matching boundary can wrap a typed failure. Raising evaluates
  its payload first; propagation appends at precisely one authored
  span via copy-on-write; fatal controls bypass typed boundaries.
  The stack must unwind each exited scope/lease once rather than
  converting a typed transfer to a fatal diagnostic early or
  reconstructing a failure after an ordinary native return.
- **Required VM evidence at integration:** positive witnesses for
  executed pattern selection/binding, Result branch selection,
  raise/propagate, and actual matching-boundary consumption; forged
  image tests for wrong arm/binding ownership, wrong branch result,
  and wrong boundary/continuation identity. Install a negative
  reference-control dispatch check for each claimed case. The
  current HIR root/effect driver is not removed by these fixtures.

## Implemented increment

The opt-in first-order island now schedules its own `Match` and
`Recover` branch selection, installs only the bindings of the selected
arm, and unwinds in-activation `Raise` and `Propagate` transfers to the
exact verified `Fallible` scope. Pattern mechanics, lexical frames and
runtime failure values still use the checked native helpers. An
unadmitted parent may still enter a separately verified arm body;
unsupported producers, general dynamic calls and suspension remain on
their existing routes. The HIR default is unchanged.

`verified_control.flx` has positive match, recovery-success and
recovery-failure, raise, propagation and boundary-completion counters
in a single enrolled program. The tests disallow reference-expression
reentry inside the VM, compare every work cutoff before normal
completion, and check fatal operand and cancellation precedence.
`escaped_control.flx` interrupts tuple/record construction and tests
that the escaped failure retains the original raise span and exact
ordered propagation notes. The independently reconstructed instruction
edges reject altered arm ordinals, scrutinees, destinations, jump
targets and register floors. The experimental compact image codec
continues to decline the new control edges.

```sh
cargo test --locked --lib exceptio
cargo test --locked --test data exceptio
```
