# 0.91.06 Continuatio: selected control and resumable callbacks

Inputs: the admitted executable module and register machine (0.91.02–03),
native call ABI (0.91.04), and checked closure/evidence descriptors (0.91.05).
Use the Memoria activation and capture ownership work; do not build a second
closure representation or reintroduce symbolic lookup in admitted VM locals.
No new surface syntax or public bytecode API.

The implemented increment is selected scalar pattern/recovery-arm entry and
the strict, closed scalar sequence fold. Pattern testing, lexical typed
boundary dispatch and binding remain in HIR; the executable verifier proves the arm's owner, index and body before
an actual selected edge can enter that code. Fold retains its two authored
ABI stages and the same work/cancellation points. A prefix forming a
non-scalar closure can complete through checked HIR once; admitted scalar
bodies return to the same VM and resume the driver. There is no retry.
A fatal failure bypasses typed recovery. Suspension/force, cleanup and
authority remain reference paths, covered by parity fixtures rather than
new VM execution. This is not a Transitus cutover.

## Implementation and follow-on sequence

1. **Typed control.** Extend the executable module with per-function match
   plans and lexical boundary continuations. Evaluate the scrutinee once;
   execute candidate tests in authored order; enter or bind only the selected
   arm. Share the runtime pattern probe and selected-tail materialisation with
   the HIR evaluator, including its copy/zero-copy and budget/cancellation
   policy. An arm's registers and slots are unavailable to sibling arms.
   Enter a fallible boundary with its checked HIR boundary identity; pop it on
   success or catch only that boundary's existing typed `Control::Raise`.
   Forward other raises and fatal diagnostics unchanged. Share `Failure`
   provenance (payload, source, propagation spans); do not recreate failures
   from diagnostic strings. A recovery plan matches the error variant and
   binds the declared fields; success bypasses recovery, and fatal errors are
   never recovered as typed errors.
2. **Suspension and explicit force.** Compile supported block bodies, but
   construct suspensions with the existing Action/capture representation.
   Admission and construction must not run a body, request authority, or
   read any host state. At explicit force use the existing effect, depth,
   cancellation and authority contract; invoke the compiled body through the
   already-guarded machine boundary. The existing iterative suspension
   executor owns contextual plans and native leaves; do not duplicate it.
   Reuse source finalization combinators: normal/typed-failure paths force
   cleanup exactly as before; fatal diagnostics bypass user cleanup.
   Native RAII cleanup remains independent. Replay makes a fresh execution of
   the suspended body, not a reused outcome or activation.
3. **One genuinely resumable native operation.** Initial selection is the
   strict sequence seeded fold (`/:`), not scan, packed arrays, stream/Arrow
   producers, or arbitrary native-call re-entry. Retain the checked sequence
   owner, reducer, accumulator, authored call span, cursor and active scope
   lease in a native continuation. For each member, issue a callback request
   to the outer VM dispatcher. It returns the first stage's residual callable
   to the same native continuation, which requests the second checked stage;
   only a completed second stage updates the accumulator and advances the
   cursor. Both stages share the existing per-element scope. The dispatcher
   must actually return to its iterative loop while the kernel is suspended:
   a Rust loop invoking `eval.apply*` does not qualify. A failure unwinds
   the pending state immediately and cannot run the next callback.
   Do not equate a function of value arity two and a source function returning
   a function: an observable first stage must run before the second. Reuse
   ABI fusion only if the earlier phase proves the first stage only binds.
   The empty sequence returns the seed without applying the callback.
4. **Independent review.** Verify callback-stage returns and register/slot
   types, authored arm order, exact lexical boundary ownership, matching
   suspension/capture and operation evidence, and the coherence of the two
   native completion stages. Admission should reject bad branch targets,
   crossing two same-typed lexical scopes, wrong branch field or position,
   force emitted on the suspension-construction path, and malformed callback
   continuation records. Build these corruption cases on top of existing
   executable validation; do not relax upstream public HIR admission.

## Execution contracts

- Preserve authored ordering, taking cancellation checkpoints and incurring
  logical work in the same order as the reference. Native cursor suspension
  incurs no new logical work. Check for cancellation at existing callback
  entry/return and native work points rather than adding a checkpoint whose
  reporting precedes a different semantic failure. Continuation transport
  itself must remain bounded. Test cancellation deterministically with
  embedding control at the callback or native-entry checkpoint, not wall
  time; assert no later callback, allocation that retains an activation, or
  resumed force occurs. Compare fatal code/span and ordered host trace.
- Preserve capture/frame ownership on normal return, partial application,
  fatal exit and typed propagation. In the VM stop using the scalar-only
  nonescaping-result frame truncation on arbitrary values; release the
  activation through Memoria's capture contract or reference finish rules.
  Budget owned continuation storage by actual retained capacity. Physical
  allocation improvements are allowed; logical work differences are not.
- Host tests need independently cut authority: unforced actions do not need
  host authority, force with an empty/insufficient grant fails without a
  host call, and repeated forcing with a grant performs the same ordered
  calls. Compare typed recovery/finalization and checks at the actual host
  edge. The default CLI alone does not exercise an embedded denied grant.
- No replay after any operands, work/cancellation checkpoint, initializer,
  or host side effect. Unsupported constructs can only become guarded
  reference islands with the path fixed before visiting the affected site or
  cause the private image to decline before execution. Bridge-backed callbacks
  remain limited by the current native-stack contract. Do not select dynamic
  evidence or infer authority from a successful previous force.

## Differential gate

`python3 benchmarks/continuatio_oracle.py /path/to/flux` checks the authored
oracle and compares VM opt-in/off in ordinary and checked-HIR CLI modes at
both optimisation settings. It independently calculates the ordered digits
fold, verifies exact stdout and meaningful failure fragments, compares
complete diagnostics against the reference mode using the same source paths,
and can sweep logical work budgets for the fold. Optional `--require-vm`
requires a selected pattern/recovery arm VM entry and actual scalar-machine
fold returns (`vm_match_selected`, `vm_recover_selected`, `vm_fold_callback_resumes`,
`vm_fold_callback_vm_returns`). `--require-fold` isolates the native gate.
`--require-full-control` is a negative expansion gate until direct typed
failure/recovery and suspension/force paths exist; parity in those control
fixtures is not proof of VM execution.
`--sweep-resources` compares exact-bit forcing against the reference and
physical frame caps against the same binary with the VM disabled, to keep
the capture policy identical. The root callback under frame cap 4 and linked
callback under cap 6 must report their original authored faults. The callback
expression's entry frame mark is sampled after application preparation,
separately from the mark used to reclaim the application upon return.

The staged six-element fold fixture computes an intermediate in its first
application and actually returns a closure. With its empty-fold control it
must produce exactly 12 callback return/resume events (two for each element;
zero for the empty fold). This callable is not eligible for binding-only fusion.
Run with the embedding regressions in the existing data test suite:
`cargo test --locked --test data continuatio`. They check unforced / denied /
replayed host effects and cancellation during a host call which would otherwise
return a recoverable failure. In the implementation, also add deterministic
fold-stage cancellation, capture-ownership and private-IR corruption tests; CLI
parity alone is not sufficient.

The isolated implementation in `runtime/engine/continuatio.rs` checks the
exact strict-fold HIR operation, its three operand identities and the two
curried scalar stages. Sequence backing remains shared. Each native request
carries an affine return token that the VM must store in the requesting
activation's continuation; a successful Prefix return does not finish the
scope, while a successful Element return must finish that same scope before
the cursor can request another callback. The module never invokes a
function, catches a failure, changes budgets or starts a reference replay.
The driver starts from an independently checked HIR call and retains the
token as a single native root continuation, separate from ordinary VM
frames. A native callback
entry is not an expression tail transfer: unlike the ordinary checked call
entry helper, it must leave the parent fold's expression scope live, resume
the pending native state before fetching the next caller instruction, and
restore the callback depth on either return path. Do not widen every normal
call frame to the size of a fold state. The entry must preserve the fold
operation's existing core tick and each application's ordinary work and
cancellation checks at the same point as before.

Typed and effectful extensions require separate executable admission and
positive path evidence. Preserve the pinned reference and the full-control
negative gate until those extensions actually execute through the VM.
