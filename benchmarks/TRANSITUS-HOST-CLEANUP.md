# Transitus: host force and ordered cleanup

Scope: regression and integration plan on the independently admitted Flux
draft at e4bd733. This does not enable a VM host operation or change the
default, the language, host grants, or native resource policy.

## Regression first

The standalone probe uses the real `fin.ensure` module with a suspended
file read and a suspended console cleanup. Injected host objects record
opens, writes and flushes without touching a user's files. It compares
prepared and independently readmitted execution, with the VM opted in
and out, under both requested optimization settings. Controlled
cancellation uses the runtime's generic-optimization policy.

Check granted, denied and revoked authority on repeated runs of the same
prepared graph. A typed primary denial still runs authorized cleanup; a
denied cleanup leaves the original primary/cleanup failure order intact.
Cancellation during input skips cleanup, and cancellation during cleanup
retains only the bytes actually committed. The output cap is admitted
before publishing the entire cleanup line, including its linefeed. No
case may retry a native operation or run later cleanup/effects after a
fatal stop.

Run from the repository root with Rust 1.85.0 and the locked dependencies available:

```sh
cargo build --locked --offline --features backend-audit --lib
TARGET="${CARGO_TARGET_DIR:-target}/debug"
rustc --edition=2021 --test -D warnings \
  -L "dependency=$TARGET/deps" \
  --extern "flux_lang=$TARGET/libflux_lang.rlib" \
  benchmarks/transitus/host_cleanup_probe.rs -o /tmp/flux-host-cleanup-probe
audit=$(mktemp /tmp/flux-host-cleanup-audit.XXXXXX)
FLUX_BACKEND_AUDIT="$audit" /tmp/flux-host-cleanup-probe --nocapture
```

On exact e4bd733 the standalone regression passed: 72 pair comparisons
(90 observed executions including references) across the two embedding
entry routes, requested optimization settings, and grants/failure cases.
All 90 audit observations used HIR. This is an observable reference
regression, not a VM receipt.

## Integration seams

1. **Admit a source-bound force.** The existing core `Execute` charges
   after evaluating its action operand. Preserve that charge, the
   active-effect and native-bridge checks, and the exact authored force
   span. A verifier must connect the owner, operand and result evidence
   before effects. Start with supported ordinary action descriptors and
   callback-free host leaves such as file read and console print.
   Unknown action kinds or unchecked evidence must decline before
   execution, never after a partially published write.
2. **Share the guarded native leaf boundary, not the old interpreter.**
   Today `Eval::execute` polls before and after dispatch;
   `effects::apply_action` and `native::apply_action` enforce the run's
   actual runtime grants and produce the existing value/domain.
   Keep those guards and ordering authoritative. Static
   `CoreOp::native_host_effect` metadata describes required capabilities,
   not granted authority, and a complete label is not proof of
   nonblocking or replay-safe execution. Keep ordinary I/O denial and
   writer errors typed, while cancellation and I/O limits remain fatal.
   `Action::DataFold` and other callback-capable operations are not leaf
   calls; they need a resumable callback protocol before any VM-only claim.
   The existing iterative action-plan cursor in `engine/contexts.rs`
   still calls `Eval::execute` for leaves and synchronous application for
   callbacks. Expose its pending force/application requests and resume
   the same cursor, rather than creating a second context interpreter.
3. **Resume ordinary action steps in author order.** The VM must retain
   the caller register/scope, original force span, result obligation
   and ownership mark. Invoke the host once after its pre-poll and
   deliver the result only after its post-poll. Use the existing
   byte meters and authorized host interfaces, with no cached authority
   or host value. A native interrupt may occur after bytes have reached
   the writer. Do not retry or roll them back. A synchronously blocked
   host call remains governed by the existing cancellation contract.
4. **Keep authored cleanup distinct from native cleanup.**
   `fin.ensure` is an ordinary library block: force primary, then
   cleanup on a returned typed outcome, then settle. The compiler
   needs verified binding/effect steps and regular continuations,
   not special syntax or special knowledge of `ensure`. Keep
   primary and secondary provenance and nested bracket LIFO ordering.
   Match and recover against checked typed outcomes only.
   Fatal/cancel paths bypass authored later steps, while native owned
   readers/scratch/reservations still drop on unwind. Preserve all
   existing declarations and public HIR admission checks.

A later positive gate must record an actual VM-owned native force and
return, and an actual resumed ordered cleanup continuation, not a
lowering decision, an unsupported fallback, or a callback inside a
legacy host driver. Require zero HIR and legacy action dispatch for that
case, exact trace and diagnostic parity with this probe, and a negative
proof that an HIR/mixed sidecar cannot pass.
