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

### Testimonium: closed Optional call evidence

Opt-in executable bodies can now carry a single Optional layer over an
admitted scalar and invoke the shared native boundary for injection
(`?1` or `@1` resolved to Optional), presence (`?+`) and unwrap (`?!`).
Admission binds each call to its authored origin, the exact Optional
payload and result equation, the resolved operation, and its verified
operand window. A Boolean or different scalar cannot substitute for the
required Optional carrier or its payload.

These three strict operations run through the existing native kernels with
their original resource charges and diagnostics. Neither abstract or nominal
witness selection, lazy defaulting, callbacks, nor any action construction
or execution is enrolled. The default backend is unchanged.
