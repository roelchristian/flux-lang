# T.C.03: Borrow checked descriptors for small closed calls

A verified scalar VM image can enter a fully saturated, root-owned named
function with one or two primitive arguments and a primitive result without
copying the callable or building a type packet for it. The already-evaluated
values stay inline until they are moved into the ordinary checked frame.
The original application charge, cancellation boundary, register
continuation, lexical-slot lease and tail reclamation still apply.

The fast path matches the live callable's exact prepared body, unbound
arity, root lexical environment, and closed signature. Legacy unary `@`
also checks its complete verified operand signature against that descriptor.
A mismatch leaves the old path responsible for the call, before either path
takes the application charge. Partial application, shaped inputs or
returns, evidence, captured callables, general action images, and the
existing wide-register path keep their previous ownership.

## Measured paths

- Use the unchanged `direct-scalar` and `tail-recursion` Machina VII
  generators (see [T.C.02](T.C.02.md)).
- Use [closed-small-call.flx](closed-small-call.flx) to check 8,000 eligible
  indirect calls alongside ordinary direct calls. The independent expected
  result is an exit of zero and no output:
  `8000 * 8001 / 2 + 3 * 8000 = 32,028,000`.
- In separate untimed `phases` runs, enable `FLUX_EXECUTION_METRICS=1`,
  `FLUX_MACHINA_METRICS=1`, and schema-2 strict backend audit. Check exactly
  zero true reference entries and refusals for each candidate VM row.
  `vm_borrowed_small_direct_calls` and `vm_borrowed_small_indirect_calls`
  count successful frame admissions through the new path; ordinary
  `vm_direct_calls` and `vm_indirect_calls` still include their previous
  calls. Compare `inline_user_type_bundles`, `shared_callable_copies`,
  `work_units`, and `call_preparations` to the exact published T.C.02
  prerequisite and confirm the values and output with explicit HIR too.
  Whole-program callable reification and the `Rc` handle are not eliminated.

Use separate, controlled release timing runs with two sessions and both
numerical policies. Check target, control, p95 and per-child peak RSS
limits per row; do not interpret an unsupported result or a noisy
observation as qualification. The production backend default is unchanged.
