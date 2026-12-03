# 0.99.09 Actio III: guarded contextual-action oracle

The scripts and injected-host tests distinguish reference semantic
oracles from independently admitted VM ownership cases. They require no real file, console, or wall-clock operation
from a fixture. The source loader reads the fixture and its named
library module; each executing host operation uses only the injected
Rust service.

```sh
cargo build --locked --lib
rustc --edition=2021 --test -D warnings \
  -L dependency=target/debug/deps \
  --extern flux_lang=target/debug/libflux_lang.rlib \
  tests/data/actio_control.rs -o /tmp/flux-actio-control
/tmp/flux-actio-control
```

The same module is registered beside `actio` in the existing Cargo
Data target: `cargo test --locked --test data actio_control`.

- **Composed Result bind:** constructing the plan is inert even with
  granted capabilities. Successful force reads and drops `first`, then
  `second`, then prints. Missing or denied first input preserves the
  typed failure and never initiates the second read. Revoking file or
  console authority between runs of the same prepared program changes
  only the affected call. Restoring it allows fresh effects and results.
  `HostEnvironment` fixes each invocation's grants; these are not
  mid-invocation revocation tests.
- **Finalization:** the actual `fin.ensure` library function is used
  inside an ordinary contextual bind. Primary and cleanup success and
  failure all preserve the settlement result, effect order and
  per-reader drop order. An ordinary contextual bind receives the
  entire settlement Result; it does not suppress the reporting step on
  a typed failure.
- **Cancellation:** after a typed primary failure, the cleanup reader
  cancels inside its first read, both with an accepted byte transfer and
  with a recoverable I/O error. It drops exactly once. Cancellation
  wins with a fatal diagnostic at the authored cleanup force, without
  reporting a settled failure or executing later effects. Reusing the
  prepared program starts a fresh host scope and settles normally.

Each case compares status, full error, and ordered host events across
both optimizer and Registrum settings, using both the prepared and
independently admitted embedding routes. For the original guarded fixtures this is a semantic oracle,
not a VM ownership claim. The separate `owned-*.flx` fixtures also assert
the context, callback and exact host-leaf entry/return counters with
zero HIR dispatch or root entries on opted-in execution.

## Transition constraints

- `contexts.rs::advance_action` advances the tracked native cursor in
  ordered, metered turns; `Demand` and `PendingReturn` separate a
  force from its resume. The reference `interpret_suspension` still calls
  `Eval::execute` synchronously. Action-plan callbacks also call
  `invoke_context`/checked application synchronously. Lowering only the
  function body or moving the loop to a different module leaves these
  reentries unresolved. T.09 needs verified, one-shot yields for both
  the callback and the non-context force, preserving the driver-owned
  cursor, queue, frame mark, type, and provenance.
- Extend T.02's typed return ownership using T.06 failure semantics,
  T.07 general force/block continuations, and T.08's resumable native
  return lane. The cursor may advance only once on a completed child
  return; a fatal or cancelled child drops its pending state and must
  not resume, retry, or replay the child on HIR. Keep depth and work
  checkpoints in their original order. A Result failure or Optional
  absence is data: preserve constructor payload, origin, and the
  selected policy, including the distinction from ordinary bind.
- Reuse the verified host operation catalogue and shared force-time
  adapters (`stdlib/effects.rs::apply_action` and `stdlib/native`).
  Static evidence or a prior authorized force is not a grant.
  Only independently verified, callback-free leaves may be invoked
  directly without a scheduling yield. This must not generalize
  the special bounded `host_leaf.rs` system-PID site into an unguarded
  call. Keep host readers and other native resources RAII-owned through
  a leaf completion or unwind. Language cleanup runs on typed outcomes
  where specified; native resources also drop when a fatal stop
  prevents a later source-level cleanup from running.
- Integration needs positive evidence for cursor yield and resume,
  exact leaf operation and authority-check hits, and one owned unwind
  when no result resumes. Add malformed/stale continuation tests
  and assert the migrated route cannot use the old contextual
  `Eval::execute` / callback scheduling edges. The signatures,
  effect type evidence, and independent HIR validation remain in
  force. T.10 separately expands this protocol to remaining callbacks
  and deferred demand.

## Native request seam

The preparatory refactor gives the existing reference driver one
`ActionRequest` path. `Demand::Invoke` owns the checked signature's
plan node until application returns. `Demand::Force` owns the
non-context action until the established force path returns. Both park
the same tracked stack in a consuming `PendingReturn`. The return
policy either returns the result as data, wraps a callback result, or
accepts a callback-produced action for the next explicit force turn.
Failures consume the pending state without resumption.

`Cursor::Request` is not an execution checkpoint by itself: it
packages work from a metered transition. The enclosing driver still
calls the original checked application and ordinary `execute`
functions, at their original authored spans. This extraction changes
neither the backend selection nor host guard decisions, and has no
claim on VM dispatch.

On an admitted whole action image the VM now owns those requests using one
ordered Reditus stack alongside ordinary calls, seeded returns and force
leases. Each checked callback owns an exact, closed unary executable body.
A raw action source and a bind-produced action must both have a proven
origin; a matching type alone does not authorize dispatch. Direct plain
blocks and exact `io.read` / `io.print` leaves retain the existing
preflight, current host grants, adapters and cancellation checkpoints.
A fatal child drops the pending state without publication or replay.

The owned cleanup fixture is a small authored settlement algorithm, not a
claim that the generic nominal `fin.ensure` is already eligible. It
records reader open/read/drop and console write/flush, including primary
typed failure, denied console, and a fatal cleanup cancellation. The
owned Result bind fixture verifies that failure stops before opening a
second reader. HIR remains the default; abstract instance dispatch,
opaque action carriers, arbitrary native leaves, higher-order native
traversal, and generic finalization remain reference routes.
