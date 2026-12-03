# Admitted execution IR

The supported reference pipeline is source → lexical resolution → inference
and evidence → typed HIR → independent admission → execution. A trusted
in-process consumer can read the admitted graph before choosing how to
process it:

- `Prepared::execution_ir()` borrows the same validated graph without
  copying or repeating admission.
- `hir::ExecutionIr::admit(&raw)` independently validates a raw graph.
  The resulting borrow prevents changes to its public nodes while it is
  live. A clone of the raw graph is not a witness and must be admitted separately.
- `hir_eval::run_admitted_in_host` uses the same reference executor.
  Its arguments include host grants, resources and optional cancellation.
  The witness contains no authority or results from previous runs.
  Host operations still check the current grant when forced.

Revision 1 names this in-process admission and inspection boundary. It
does not freeze internal Rust node layout, promise a portable wire
format, or trust arbitrary Rust backend code. A future backend must
independently preserve the
[observation contract](observational-equivalence.md), including evidence,
order, effects and admission. This change adds neither native code
generation nor runtime dispatch through arbitrary backend plugins.

## Where an implementation change spreads

Run `python3 -B benchmarks/layer_audit.py BASE HEAD` in a checkout with the
two refs. It walks committed trees, counts stored Rust bytes under
`src/`, and groups changed paths by subsystem, including tests and docs
separately. A move counts as a removal and an addition. These numbers
show the review surface; they do not prove that code is duplicated or
capture its cognitive cost, build time, or binary size.

At `730e518` there were 298 tracked Rust files under `src/` (3,649,244
bytes). The compiler accounted for 109 files and 1,633,145 bytes; runtime
for 87 and 974,103; standard library for 56 and 619,538. The remaining
46 files account for 422,458 bytes.

| Change | Touched production Rust paths | Interpretation |
|---|---:|---|
| Lexical callback roles (c778a3b → 912dfd3) | 14 across compiler and CLI | The same role must reach local parsing, forward arity discovery and module interfaces; these readers must not each invent it. |
| Decimal coefficient alignment (628cca2 → bb4f942) | 2, both runtime | Ordering is already centralized; a change to the comparator does not need parser, validator or CLI edits. |

For new forms, prefer a shared lexical or semantic descriptor and
measure the integration spread. Keep the independently validating
boundary separate even when producer and consumer share a contract:
eliminating that check is not a simplification.

### Vocatio: checked scalar return handoffs

An opt-in executable image records the owner-local instruction and result
register where a verified scalar Flux call can resume its caller. Independent
admission checks the callee's saturation and result type, the operand
register window and return destination, and the exact edge past that call's
verified `Finish`. A tail transfer still replaces its current activation;
a non-tail transfer records the verified handoff. Partial, native and
builtin calls keep their existing `Finish`.

This does not widen executable eligibility or replace general callable
preparation. Whole or shape-bearing results, general dynamic closures and
callbacks without an admitted scalar transfer still use the existing
checked paths.
