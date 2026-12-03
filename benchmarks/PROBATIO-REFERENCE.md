# Probatio IV: optional reference-entry witness

A build with the developer feature `backend-audit` can extend its existing
schema-2 sidecar. Set `FLUX_BACKEND_AUDIT_REFERENCE=observe` or `strict`
together with `FLUX_BACKEND_AUDIT=PATH`. An absent reference option leaves
every legacy sidecar field unchanged. The option without a sidecar has no
effect; an invalid explicit mode with a sidecar fails before execution.

For bounded per-entry attribution of those counters and the four reproduced
blockers, see [Probatio V](PROBATIO-V.md).

- `reference_eval_entries` counts calls to the recursive `Eval::eval`
  boundary even when the next step would select a VM image rather than
  dispatch any HIR node. It is distinct from `hir_eval_entries`, the
  legacy count of actual HIR node dispatches.
- `reference_audit` is the requested mode. `observe` is passive.
- `reference_reentries_refused` counts entries attempted inside the
  currently executing verified register machine that `strict` refused.
  The refusal is fatal and precedes node dispatch or VM re-selection.

Strict scope follows an admitted machine only while it executes. It does
not select a machine, prohibit unrelated HIR ingress, promote a backend or
change Flux's default. Separate executions, including nested embedding
requests, own separate audit scopes. Legacy backend classification is
unchanged for preview compatibility; strict qualification must check the
additional zero entry and refusal counts and all existing ownership gates
for each execution, not interpret `backend: vm` as sufficient evidence.

## Narrow full-image ingress

A script and REPL inspection both evaluate a suspended root action before
reading its value. An opt-in register image can own the pre-evaluator
root for a single integral (`n` or `z`) expression and independently own
all eager scalar initializers. It uses the existing `ClosedAction` force
contract and the startup slot schedule. For an unsupported program the
new full-image claim declines before runtime work, preserving earlier
preview islands and reference behavior. This does not enroll a bare
non-action HIR entry, non-scalar eager globals, open evidence, arbitrary
actions, or general REPL/embedding workloads.

## Integrated draft evidence, not qualification

This matrix is a Linux developer-build comparison against HIR mode of
the same integrated source, at both optimisation settings. It is not a
release receipt. A positive internal witness is not evidence of VM-only
ingress.

| Observation | Whole ingress under strict audit | What ran |
|---|---|---|
| [Guarded cleanup](actio_iii/owned-cleanup.flx), [mapped bind](transitus/actio-iii/mapped-bind.flx), [typed replay](transitus/actio-iii/typed-replay.flx) | Pass with opt-in | Context returns, callbacks and checked host leaves; zero reference entries. |
| Bounded integral REPL, prepared inspection and independently admitted scalar embedding | Pass with opt-in | Scalar startup and a verified root; static REPL inspection does not evaluate. |
| [Query → stream → fold → ready numeric comparison](nucleus_ii/ready-in-query.flx) | Blocked | One image finishes the query callback, two stream callbacks and the fold. It commits the ready packed kernel only with optimisation. It still reaches the outer HIR startup/root driver. |
| [Optional/Result sequence traversal](traversatio_v/owned-contextual.flx) | Blocked | Six traversals publish, and eight callbacks return in the VM. Outer printing and action ingress still use HIR. |
| Ready-kernel first fault | Blocked | The optimised image replays once locally and preserves authored fault and output order. Its outer ingress is still mixed. |
| [Staged action-produced input](nucleus_ii/staged-once.flx) | Blocked | Declines the image, follows HIR and produces the source effect once. |
| Synchronous callback on an unowned stream source | Correctly refused | A real attempted HIR re-entry inside the image is refused once. Effects already observed stay visible; later effects do not run. |

`reference_eval_entries` counts all true recursive entries, including
ordinary startup and driver-side wrappers outside the running image.
It does not attribute a mixed run's entire count to eager initializers.
`reference_reentries_refused` counts attempts from inside a running
verified image that strict mode stops. In strict mode, an unchanged mixed
run with a nonzero first count and zero refusals still fails whole-ingress
qualification, even though the admitted machine did not re-enter HIR.
The separate `startup` and legacy root-driver counters report actual
ownership and help distinguish the two cases. The sampled route tool's
`--require-vm-only` mode and both packed CLI/phase witness runs request the
same strict attestation. Calibration preview accepts legacy rows, and
paired timings run without the witness environment.

Open gates include non-integral and arbitrary roots, aggregate startup,
general contextual/host and native-callback cases, and staged packed
plans. The full independent correctness/ownership corpus, release
performance receipts and cross-platform runs remain required; keep HIR
as the default and the reference oracle. This draft does not waive
those gates, remove either backend or certify production ingress.

## Earlier Linux performance calibration

These warm evaluation-phase medians are for **T.11 revision
`87ce2270699859d75fe0b9a60f2e3c23ca25ac13`**, before the contextual
T.10/T.11 convergence and this draft. They compare the two backend
settings of one Linux x86-64 release build (Rust 1.85.0), not independent
release binaries. Each median is from 21 alternating paired samples after
warm-up. The timed runs did not collect audit or operation counters;
separate instrumented runs established semantic parity and witnessed
individual paths. The focused named-ready comparison was pinned to
one CPU. Lower is better.

| Optimised workload | HIR median | VM opt-in median | VM/HIR |
|---|---:|---:|---:|
| Packed expression | 0.351 ms | 0.332 ms | 0.94× |
| Fused comparison | 0.225 ms | 0.202 ms | 0.90× |
| Packed contraction | 0.401 ms | 0.435 ms | 1.08× |
| Named ready fork | 0.198 ms | 0.242 ms | 1.23× |
| Deferred order | 11.967 ms | 19.938 ms | 1.67× |
| Stream demand | 19.268 ms | 31.651 ms | 1.64× |
| Stream capture escape | 0.134 ms | 0.243 ms | 1.81× |

The named ready fork without optimisation was 2.150 ms on HIR versus
2.219 ms with opt-in (1.03×). These are sampled results, not a general
speed threshold or a cutover gate. The converged contextual tree and
this draft have **no timing run**. No release-level throughput, memory
or platform claim follows from this calibration.

```sh
cargo test --locked --features backend-audit --lib hir_eval::engine::audit
cargo test --locked --features backend-audit --test tooling probatio_reference
```
