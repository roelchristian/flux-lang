# Transitus checkpoint: closed scalar root actions

Implement one narrow Continuatio prerequisite inside the existing blocked
Transitus draft. The input is an authored uncaptured top-level plain
suspension `! =>` with no declarations, no block steps, and a tail already
supported by scalar lowering that checks as `n` or unit. The first
positive CLI probe is `! =>` followed by `+ 20n 22n` (status 42). This
does not change the default, admit arbitrary suspended actions, or make
the whole-program gate pass.

1. Bind the executable root plan to the exact independently admitted HIR
   suspension, source span, verified tail and declared status type. The
   independent image verifier must check ownership, plain suspension
   and empty steps, the empty capture proof, tail identity, arity,
   executable operand verification, and malformed alternatives. Compile
   or decline at image selection before resource charges, initializers,
   or host interactions. Never try legacy execution after selecting a
   verified executable root.
2. Separate suspension construction from explicit root force. Preserve
   the former expression's charge/depth/cancellation rule, force entry
   and successful exit checkpoints, effect-depth lease, child lexical
   frame admission, scalar guard order and final status conversion.
   Keep proof-controlled native scalar kernels and shared accounting;
   do not re-enter HIR expression, block or root-action dispatch.
   Checkpoint evidence records actual construction and force separately,
   not just a matching syntax or audited image.
3. Compare exact CLI status/stdout/stderr and logical work across both
   optimizer policies, work/depth/frame/exact limits, and pre-cancellation.
   Test malformed executable root ownership, wrong tail or suspension,
   and authored fault provenance. Require positive VM instructions and
   both root-stage counters in a single VM-only public script audit,
   with zero HIR dispatch, legacy root, or fallback. Unsupported effectful
   and stepped roots must retain the original observation. The complete
   Transitus release verdict remains blocked by other root/control and
   kernel gaps.

## Evidence

The independent comparison against the previous schema-2 debug build
passed 1,758 exact CLI cases, including 92 verified VM-only routes,
and 120 nested-force comparisons for the unchanged fallback. Both
modes enter/fail the same authored action at their existing native
bridge cutoff. A deterministic unit sweep cancels at each runtime poll
from before construction through successful root return; observed
error values and spans agree. Independent embedding checks run with no
host authority and fail-on-access streams; pre-cancellation retains the
root span, and inspection displays `256` while script status conversion
rejects it. The full Transitus gate is still held.
