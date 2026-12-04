# Vocatio III: checked calls from a register window

Build the current tree with `cargo build --locked --bin flux`, then compare
the reference evaluator and the experimental VM using the same executable:

```sh
for optimize in 0 1; do
    for vm in 0 1; do
        FLUX_OPTIMIZE=$optimize FLUX_REGISTRUM=$vm \
        FLUX_EXECUTION_METRICS=1 FLUX_MACHINA_METRICS=1 \
        target/debug/flux phases benchmarks/vocatio.flx
    done
done
```

The witness is three lines: `21`, `42`, `55`. The fixture uses one
three-argument direct call with independently computed operands, selects
a callable at runtime, constructs two partials, and invokes them in
tail and non-tail positions.

In the VM run, `vm_register_calls` identifies the wide direct transfer
without a transient argument vector; `vm_indirect_calls`,
`vm_partial_calls` and `vm_tail_transfers` check the other paths.
`direct_value_buffers` counts argument-buffer sites, not allocator
operations or bytes. Since Transitus C.02, the verified VM scalar path
uses inline operands too; `vm_inline_scalar_calls` counts that separate
transport, not wide register calls. Partials still own a tracked backing.
In particular,
`partial_backings` records retained prefix allocation, not saturation.
The same checked source order and logical work must hold in both runs.
This is a structural result, not a throughput claim.

Historical pre-Transitus C.02 comparison: standalone Linux x86-64
development build, Rust 1.85, matching result and counters with both
numerical optimization policies:

| Metric | Reference | VM |
| --- | ---: | ---: |
| Logical work | 83 | 83 |
| Call preparations | 8 | 8 |
| Direct argument-buffer sites executed | 16 | 15 |
| Wide register transfers | 0 | 1 |
| Indirect calls | 0 | 5 |
| Partial backings | 2 | 2 |
| Tail transfers | 0 | 2 |
| Tracked peak bytes | 1,520 | 2,600 |

The VM reserves tracked scratch for registers and continuations. This
historical measurement demonstrates the removal of one transient direct
buffer, not lower total memory. It does not measure allocator operations, RSS or throughput.

## Transitus B.07: closed factory and shaped indirect calls

The first Vocatio II increment extends the existing captured `@` lane.
The compiler and independent executable verifier follow a bounded
chain of immutable bindings, checked factory calls, plain block
tails and at most two known branch-selected targets. Each target
retains its own authored callable body, exact curried prefix and arity.
A same-typed sibling is not proof. The live callable must carry that
exact prepared descriptor. Its capture environment stays the one
created by evaluating the original factory; the proof does not create,
move or cache the captured values.

A shaped partial records its operands without checking the shape yet.
At saturation, the existing shared application entry validates the
inputs and creates the usual return guard when the declaration has one.
A tail transfer retains that guard at the same logical owner depth. On
return, the innermost guard runs first, at its authored call span, before
a pending outer check or the parent's destination is published. The
machine does not recursively run a user body from native Rust and does
not ask HIR to finish a verified captured call.

The tests exercise an escaping closure returned by a named factory in
an explicit VM root, and a shaped two-link indirect tail chain in a
verified callable island. The shape test separates the island's ownership
from the surrounding preview root. Both distinguish resource charges and
authored diagnostics from VM counters. Independent image tests substitute
a same-typed closure, a callable with a different refined contract, and
the wrong stored prefix; each must be rejected.

```sh
cargo test --locked --features backend-audit --lib vocatio_
python3 -B tools/transitus_census.py
```

A finite choice can contain a true partial on one branch and a
saturated factory on another, even when their types match. An authored
tuple of two or three operands with a saturated first stage can also
drive a singleton chain of verified user bodies. The VM evaluates
the whole tuple first, then parks its backing on the tracked return
stack during intermediate bodies. Only the final stage may replace
the parent expression. An operand failure wins over a first-body
failure, and each returned shape check settles before the next stage.
The old inert scalar dyadic prefix path is not part of this addition.

A concrete Optional constructor annotated inside such a callable is
lowered to the checked native Optional leaf. This is not evidence
for abstract constructor, row or ordered-action ownership: a generic
factory's constructor evidence can be stored in a different lexical
activation, and the old capture-only ingress preflight is not a proof
for arbitrary internal VM calls. More than two possible branch owners,
unproved function parameters or projections, general tuple bundles
and cross-image ownership are also outside this admission. The default
is unchanged.

### Closed-result lexical constructor cohort

The evidence-lane fixture is `tests/fixtures/captura-ii/inherited-constructor.flx`.
The same factory receives Optional and Sequence values but returns the same
closed `n -> n` type. The returned closure therefore needs its parent's
lexical constructor witness, not information from its own type or arguments.
Its authored `@1` call and subsequent generic call both consume that witness.

Only explicit VM mode can select this action image. Preview keeps the previous
root-selection domain. The verifier reconstructs the signature substitution for every
enrolled named call. This lane permits exactly one quantified `applicative`
constructor with scalar payloads, a fully saturated direct call and a closed
result. A returned closure must be the exact literal body of its factory.
The initial call sites prove Optional or Sequence; a downstream call may
forward the exact lexical slot. Runtime checks use the existing checked
specialization and retained lexical environment. They validate the planned
edge and never select a callable from the shape of a runtime value.

This is not arbitrary indirect contextual dispatch. Generic reification,
open result signatures, other constructor families, higher-order formal
callables, and cross-image or startup-supplied witnesses remain outside
the cohort.
