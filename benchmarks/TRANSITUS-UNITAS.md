# Unitas (0.101.03): program-level executable ownership

Typed HIR remains authoritative. Each physical image is independently
verified against it before program admission. A second, private ownership
proof ties those images to a common representation; it neither merges
their instruction arrays nor changes which programs lower.

| Boundary | Ownership proof |
| --- | --- |
| Root schedule | Match the ordered bindings to the independently admitted lexical root slots and verify each initializer function's HIR body, origin, zero arity and static result. Cache only that verified schedule, linked to this HIR admission's lexical identity. Evaluated values, effects, host grants and runtime budgets are never shared. |
| Entry | Match the exact HIR entry and physical function. Preserve full-image priority over the action image. Only explicit VM policy may use the separate scalar-entry claim; preview retains its pre-existing entry behavior. |
| Callable / action | Resolve exact HIR body or authored suspension within a region; the same HIR body may have separately proved implementations in different physical regions. A region-qualified ID cannot be replaced with the same numeric ID from another image. |
| Call | Match caller, instruction PC, authored source, call ID, exact ordered operand window, and callee descriptor from the independently verified image before the execution state is constructed. A matching arity or signature is not a substitute for the actual owner. |
| Resume | Ordinary returning calls target the boundary after the exact same-source Finish. Demand or force that retains its caller keeps the Finish boundary and destination. An immediate result or partial application does not pretend to be a continuation. A legacy synchronous return does not prove callback-free execution. |
| Native demand | A closed stream or query terminal can own its producer graph even when its terminal descriptor has no direct callback. Seeded stages, traversal and matrix-free spectral callbacks have their own admitted identities. Dense spectral computation stays callback-free. An opaque legacy stream/query terminal does not certify callback ownership. |
| Deferred construction | Stream/query producers and contextual action constructors retain their checked callback identity where available. Constructing a plan or an action is not permission to perform its demand or effect. |

The three region roles are full image, callable islands and action image.
Within the admitted paths an ordinary VM transfer remains in its physical
region. The runtime's older HIR-driven fold adapter can still discover a
compiled body in another region after reference-side preparation; that
adapter is explicitly not an owned inter-region VM transfer. Existing
runtime evidence, capture and shape checks remain required. This step does
not admit new startup, root, dynamic call, native or effect cohorts.

Explicit VM retains Electio's pre-execution refusal order. Preview can
still use the reference route in supported mixed workloads. Nothing in
this proof restarts work or weakens the independent typed HIR or
executable verification gates. HIR remains the production default.

Run the program-ownership mutations and the existing ingress and
composition guards with:

```sh
cargo test --locked --features backend-audit --lib unitas
cargo test --locked --features backend-audit --test tooling electio
cargo test --locked --features backend-audit --test tooling probatio_reference
python3 -B tools/transitus_census.py
```

The tests exercise exact startup ownership, wrong region identity even
with identical numeric coordinates, displaced operand windows of the same
width, same-typed sibling claims, forged result registers, skipped return
obligations and false callback-free classification of deferred demand.
This is an ownership integration gate, not T.B.06 end-to-end execution or
T.B.20 production qualification.
