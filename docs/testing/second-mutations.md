# Second-tranche regression sensitivity

These three controlled mutations changed executable implementation code, not
fixture input or expected output. Both compiled and were rejected by the retained
runtime assertions. Each source file was restored in a `finally` block, and the
restored tree was rebuilt. No production-code change remains in this tranche.

| Mutant | Retained witness | Observed failure |
| --- | --- | --- |
| In `src/runtime/resources.rs`, debit zero units instead of the requested units in `WorkBudget::charge` | `resource_limits::memory_and_work_limits_fault_before_executing_later_statements` | The bounded 8×8 matrix multiplication incorrectly succeeds under work limit 400; the expected-failure assertion rejects status zero. The independent preceding memory-limit case still succeeds as a test. |
| Parse but discard `FLUX_MAX_ELEMENTS` in `support::semantic::Policy::from_limits` | `monas_ii::ordered_sequence_collection_and_traversal_agree_and_stop_at_empty` | Traversal incorrectly produces eight results under ceiling five; the expected-failure assertion rejects status zero. |
| Replace the per-type node counter with an atomic cumulative counter shared by the inference context | `type_admission::independent_polymorphic_types_do_not_share_an_admission_budget` | The new fast law rejects the erroneous cumulative quota with a structured type-complexity failure. Each individual type is small; only their total exceeds 16,384 nodes. |

The first mutation checks the production work meter. The second checks the new
CLI-to-embedding policy bridge. The third checks that the new small compiler law
detects a shared-quota defect while the original scale witness remains enforced
in extended validation.

All commands used Rust 1.85.0 and `cargo test --locked --offline --test TARGET
TEST_NAME -- --exact`. All returned 101 with `test result: FAILED` and the
intended test assertion, rather than a compilation error. Commands, exact
replacements and diagnostic excerpts are in
[second-mutations.json](second-mutations.json). Raw logs are temporary local
session artifacts identified there.

This is selected sensitivity evidence, not a suite-wide mutation score. It does
not justify retiring independent numerical oracles, ownership evidence or
allocation/resource contracts; those remain active.
