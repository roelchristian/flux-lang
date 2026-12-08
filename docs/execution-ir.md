# Admitted execution IR

Source passes through lexical resolution, inference, and typed HIR lowering.
Independent admission checks the resulting graph before execution.

- `Prepared::execution_ir()` borrows the graph already admitted during preparation.
- `hir::ExecutionIr::admit(&raw)` independently validates externally
  constructed or cloned HIR and returns an immutable borrow of that graph.
- `hir_eval::run_admitted_in_host` executes the admitted graph with the current
  scoped `ExecutionBackend`, explicit host grants, runtime options, and an
  optional cancellation token. Host operations check the current grant when
  forced. [Backend selection](implementation.md#registrum-scalar-execution-experimental)

The borrow is an in-process witness for that graph. Changes to lowering and
execution must preserve the checked behavior across verification boundaries.
[Observation contract](observational-equivalence.md)

## Inspect VM admission

`FLUX_EXECUTABLE_IR=1 flux plan FILE` adds two static reports to the numerical
plan. Each report can be validated or declined independently.

- `executable_ir` reports the private register image, including function,
  instruction, constant, and call-site counts and the form of the entry.
  The verifier checks types, evidence, register initialization, operand order,
  lexical ownership, and source spans against admitted HIR.
- `startup_schedule` reports the verified root schedule. It counts early and
  dependency-group callable installations and eager initializers, and reports
  how the schedule handles the entry. The verifier checks startup ordering and
  the exact entry against independently derived lexical slots.

Planning stops after inspection. Check executing routes with the ownership
audits when you need evidence of backend selection, actual startup, or
continuation behavior. [Backend audit tests](../tests/tooling/backend_audit.rs) ·
[Ownership verification](../benchmarks/qualification/TRANSITUS-OWNERSHIP.md)
