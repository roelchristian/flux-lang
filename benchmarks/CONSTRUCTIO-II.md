# 0.99.03 Constructio II: VM-owned structural construction

This slice enrols ordinary blocks and closed first-order structural
expressions in verified opt-in islands. The VM enters each block's checked
lexical layout, installs callable shells before any initializer, reserves and
publishes authored bindings in order, and replaces—not nests—the expression
scope when entering a block tail. Shells still use the runtime's shared linked
environment. The pending lexical lease follows the owning activation and
cannot survive an abandoned tail transfer.

The VM admits payload storage before evaluating a sequence or record and
preserves authored field order. Dictionaries use the same cursor as the HIR
evaluator: preflight, evaluate key, canonicalize and charge it, check duplicates
at the key span, then evaluate that key's value. Nominal construction instead
evaluates every payload first, then uses the shared nominal depth, work and
allocation rules. The private image verifier reconstructs each register and
stage from admitted HIR, including exact lexical layout and slot, operand
ordinal, nominal identity and instantiated payload types.

New witnesses in `flux phases` with `FLUX_EXECUTION_METRICS=1` count actual
ordinary blocks and local publication, plus completed sequences, records,
dictionaries and variants. They do not certify startup, actions, fallback-free
ingress or general callbacks. Pending/published values can have different
physical allocation costs; the logical work gates and reference semantics
remain unchanged. The existing bounded tuple path is not made to reserve a
wider pending slot merely to support the newly admitted shapes.

Reproduce with Rust 1.85:

    cargo test --locked --features backend-audit --lib constructio
    cargo test --locked --features backend-audit --test tooling transitus_structural
    python3 -B tools/transitus_census.py

The strict test rejects actual HIR re-entry while a fixture is executing in
the VM, compares first faults around work/depth/cancellation and forges block,
key/value and nominal instructions. The shell fixture includes a locally
defined callable used by an earlier initializer, a nested ordinary/tail
handoff and authored record/dictionary order. The tail fixture retains a
bounded frame count on a constrained native stack. Keep the HIR default.
Higher-order closures, shape returns, general match/recovery and actions are
follow-up items.
