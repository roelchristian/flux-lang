# Captura II (0.99.04): closure ownership preflight

The corpus was calibrated on the T.02 Reditus checkpoint. The opt-in T.04
slice transfers callable construction/reification, admitted closed lexical
applications and native lexical injection without running the reference
evaluator inside those islands. The existing HIR default does not change.
Run with pinned Rust 1.85:

```sh
cargo test --locked --features backend-audit --test tooling captura_ii
cargo test --locked --features backend-audit --lib captura_tests
```

| Fixture | Reference contract | Separate VM proof needed |
| --- | --- | --- |
| `independent.flx` | Two factory calls return distinct captured scalars; aliases, two partial stages, projection and indirect application preserve each environment. | Actual anonymous construction, preserved partial stages and VM continuation from the applied descriptor, with distinct capture identities. |
| `recursive.flx` | Early aliasing of a local shell defers its read of a later binding. The recursive group escapes twice and each group uses its own value. | Shared linked shell installation before the ordered value steps, and owned operator transitions through an escaping local group. |
| `evidence.flx` | One authored closure retains its constructor witness separately in optional, sequence and success/failure result environments. Running an occurrence again uses the same lexical witness, not the last instance. | VM closure publication through the same admitted witness, then witnessed dispatch and owned return. Callback-heavy native operation completion remains subject to the later traversal gate. |
| `injected.flx` | Optional, sequence and Result injection use distinct admitted witnesses in escaping closures. The Action witness still constructs inertly and executes only when forced. | Six callback-free approved injections, non-VM Action decline before evaluating its operand, and independently verified lexical head. |
| `nested-opaque.flx` | A nominal-typed return is the tail of nested lexical blocks in the first element of a tuple. The sibling still reads the outer original value. | Output `(parcel 7, 7)`, matching logical work and actual owned call/block/variant transitions. Resolve reclamation before frame reuse and do not consult the retired tail environment on return. |
| `fault.flx` | Saturation of one partial succeeds, the next faults in the callee at the division span, and the later call and print are not reached. A smaller work allowance must preserve the first earlier failure. | On an enrolled VM subgraph, the failing body terminates its exact continuation without replay, publishing a result, or switching to reference evaluation. |

The success fixtures compare exact stdout and process diagnostics across both
CLI routes and optimizer settings. The prepared Rust embedding compares
logical work, output and same-instance repeat runs. Existing
`user_closure_builds` and body-entry/capture-read counters are deliberately
separate: a reference-built closure can execute entirely in a VM body.
Ordinary print/force and existing callback bridges are explicitly outside
this preparatory evidence.

## Ownership and remaining work

- Reuse the admitted body `CallableDescriptor`, `Origin` and
  `CaptureSite` relationships rather than supplying a new capture layout.
  Independently rederive closure construction from its authored HIR
  expression (exact expression, body, formals, lexical owner and destination
  type). Reification of a named function must resolve the exact symbol and
  specialize once using the surrounding witness. Reject same-signature
  substitutions of body/owner/slot; matching types alone is not a proof.
- T.03's ordinary linked shell installer still owns local definitions.
  That installation is distinct from reifying or creating an escaping body.
  Through `capture_environment` and `snapshot_named_reference`, snapshot
  only when the existing bounded, frame-free readiness rules allow it.
  Forward/recursive and inherited-evidence environments remain linked.
  A closure may outlive its current activation, so do not reclaim a linked
  parent merely because a result register is a callable or contains one.
- A bounded immutable source chain resolves named/anonymous values and stored
  partials. It rejects indirect operations with unknown owners before entering
  the enclosing island, rather than on an already evaluated operand. Checked
  partial/indirect call sites carry the authored typed operands and residual
  signatures. They use the existing `prepare_apply` path with live checked
  evidence, not a duplicate argument, specialization or allocation policy. For saturated user calls, map the exact returned
  body into the same verified image or the shared transfer protocol, and
  publish only at its checked return site. Local and escaped capture parents
  are not interchangeable with root-linked callees. T.05 owns the shaped
  pending-return contract, not a parallel closure continuation.
- The callback-free contextual injection lane selects Optional, Sequence or
  Result from the admitted lexical constructor via `contextual_method`, never
  runtime operand-type guessing. Admission of each such body has an actual
  lexical-frame preflight; internal callers needing this preflight are not
  enrolled. Native traversal or callback resumption that still invokes the
  recursive evaluator cannot be certified VM-only.
  Classify that dependency explicitly rather than extending a terminal call
  to hide the re-entry (T.08/T.10).
- The phase counters witness ordinary anonymous construction, named
  reification and contextual injection separately from body entry or a
  captured-variable read. The runtime tests turn on the strict call-region
  guard and reject recursive reference entry during the enrolled machine.
  The independent verifier rejects same-typed capture symbols,
  constructor evidence, body IDs and resume destinations independently;
  do not count a body entry or shape of returned output as evidence that
  construction was owned. Preserve logical work and authored faults;
  never retry after evaluation, admission or transfer has committed.
