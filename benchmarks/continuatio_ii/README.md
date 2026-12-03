# 0.99.08 Continuatio II: staged sequence fold/scan contract

The fixture uses a computed reducer operand and a genuinely executable
first application that returns a closure. It is not the bounded
direct-scalar scan pilot. It exercises both stages of each strict
sequence element, and the callback, seed, and source operand order.

```sh
cargo test --locked --lib continuatio::gate_tests
```

The same source is exercised as a fold and as a scan. Competing operand
faults establish strict left-to-right admission. The callback can
fail during its first application or during the returned callable's
application to the element, after two earlier elements completed.
The scan does not publish a partial prefix. The work sweep compares
the full error (including authored provenance) and effect prefix up to
the expected terminal error. On success the poll sweep cancels the
real token at each successive cooperative checkpoint, including
inside both application stages, and compares output and full status.
A successful scan externally publishes one complete, seed-prefixed
sequence. The regressions run with both optimizer and Registrum
settings. They do not prove that the general path is currently VM-owned
or certify a memory or performance improvement.

## Ownership seam

In the reference driver, `execution.rs::eval_native_call` recovers
the checked descriptor from the admitted HIR and evaluates its
authored operands using `eval_owned_operands`. Only then does
`invoke_kernel_call` select the post-operand native path. The current
fold may allocate a separate scalar machine; its `advance_fold`
prepares each callback and can still call `finish_application` for an
unadmitted or callable-returning body. The bounded scan pilot also
starts after the operands and advances its own restricted scalar
driver. Neither choice supplies general VM caller ownership.

`continuatio.rs::ReadyFold<O>` owns the backing, reducer, index and
output policy (identity for fold, admitted prefix for scan).
`step` issues the first unary request. Only its successful return
may select the item and issue the second unary request. Only that
second successful return may settle the element frame, update the
accumulator and append to the scan buffer. End of input consumes the
cursor and publishes the final value once.

## Admitted VM transfer

The verified call sequence and T.02 return stack share custody with a
seeded stage. A site can be enrolled when its two exact lexical callback
origins and their existing bound prefixes can be reconstructed from
admitted HIR. The owner trace follows immutable aliases, named factories,
ordinary block tails and supported applications, but declines open type
evidence, opaque function inputs or unproven callback choices before
execution. The owner and its transitive calls must not demand a deferred
stream or query: a plan can retain callbacks whose bodies the machine
has not admitted. No separate
machine or second return stack is constructed for this path.

| Edge | Verification and runtime custody |
|---|---|
| VM call into seeded kernel | An admitted `CallId` resolves to a strict `SeededFold` or `SeededScan` site. Bind it to its originating expression, owner function, and exact callback/seed/source definition registers in authored order. Independently derive `A -> X -> A`, seed `A`, source `[X]`, and result `A` or `[A]`; reject contextual/dense variants and hidden lifted domains. Tie the result register and legal post-call resume PC to the same site; require existing flow, depth, and finish/guard checks. |
| Request and callback return | Save one ordinary T.02 caller continuation at the native boundary. A native-owned stage in that same stack carries a non-cloneable `PendingFold` and exact site/index/phase/result contract. The first request has argument `A` and return `X -> A`; the second has argument `X` and return `A`. Verify admissible call conventions, and check actual dynamically selected callable and evidence through the common ABI. An immediate partial may return without pushing another activation, but it must go through the same one-shot stage acceptance. |
| Closure, scope, and shape completion | T.03 supplies checked evaluation of general operands and local/block entries; T.04 supplies closure materialization, captures, and indirect/partial callable ownership; T.05 supplies pending return-shape completions. A callback only becomes a completed stage after its return checks and frame settlement succeed. Keep the element mark distinct from each application's mark. Preserve each live activation required by the returned callable or accumulator. |
| Native result delivery | When end of input consumes the cursor, validate/publish its result through the stored native caller's one destination and resume PC. This is not the same edge as a callback returning to the native cursor. Each register publication happens once; no stage may return after its cursor has completed or been dropped. |
| Error, cancellation, and malformed transfer | Release the pending cursor and its tracked storage without publishing, consuming another item, resuming a second time, or retrying on HIR. Independent verifier tests should tamper with site owner/operation, source register order, arity, stage result, destination, and resume target. Runtime-internal negative tests should demonstrate wrong-phase, stale, and duplicate return rejection. |

Existing native operand checks and scan prefix allocation must occur
before any callback request, including on a short or empty input.
Preserve work and cancellation locations in callback preparation,
execution, completion and result publication. Static eligibility
decline can occur only before consuming any part of the claimed route;
once executing, a failure is not an instruction to restart.

The `vm-staged.flx` entry fixture asserts actual ownership: a closed
VM caller evaluates all three operand expressions, then its computed
reducer enters and returns from both callback bodies. The strict test
forbids entering the reference evaluator from the machine. It compares
work exhaustion and cooperative interruption through the authored
stages, including the first operand fault and both callback stages.
The published sequence is stored in the caller's one verified result
register; the caller's remaining Finish guard must still succeed.

`shaped.flx` and `shape-return-fault.flx` check that a shaped stage's
input guards run before its body and return guards drain before the
cursor may accept the element. Test with pinned Rust 1.85:

    cargo test --locked --features backend-audit --lib seeded
    cargo test --locked --features backend-audit --lib continuatio

`nested-seeded.flx` exercises an inner seeded fold in each outer callback
stage; 14 native sites settle through the same ordered return stack.
The negative fixtures `open-contract.flx` and `deferred-demand.flx` retain
exact output and work in both modes without claiming a seeded site.
The prior bounded scan pilot is not an alternate execution route here.
Unsupported operands/callbacks, general traversal and the outer ingress
retain their existing behavior. HIR remains default.
