# Shared in-process runtime contracts

The `equivalent`, `equivalent_canonical` and `equivalent_policies` helpers formerly
lived in `data/specialised_arrays.rs`, despite serving arrays, mathematics,
statistics, actions, collections, streams and resource contracts. Their owner is
now `support::semantic`; every caller imports that owner directly and the old
compatibility module is removed.
The six array kernel tests moved into the numeric-kernel section of the
permanent `arrays.rs` family without assertion changes.

One fixture previously started two admission/introspection processes and four
execution processes per policy. It now parses and prepares its source once,
independently validates the resulting HIR, and executes each policy twice:
once optimized and once generic through the prepared embedding interface. Each
run creates a fresh evaluator and captures completed output even on failure.
Both observations must agree on exit status, stdout, full structured `Error`
values and complete rendered diagnostics. Original
expected output and diagnostic-fragment assertions remain unchanged, including
exact `test.flx` source locations. Successful cases require exit status zero.

Policy conversion covers every ceiling in the existing CLI configuration:
rank, elements, tracked memory, work, exact bits, numerical iterations, logical
depth, lexical frames, input bytes and output bytes. It also preserves explicit
optimizer selection. RuntimeOptions are validated; frame and byte scopes are
applied inside the 8 MiB semantic worker. Unknown names and invalid values fail
instead of silently weakening a contract. Duplicate settings use the CLI's last
value, and zero is valid for byte limits. Ambient limits are ignored as before:
the former process helper explicitly cleared them for these equivalence cases.

CLI agreement is owned by a selected set of existing resource tests using
`equivalent_cli` or `equivalent_policies_cli`. Those opt-in helpers retain CLI
`check`/`hir` admission and both execution routes under both optimizer policies,
and additionally compare each observation against the in-process host. These
qualification cases retain all four in-process combinations: prepared and
independently admitted HIR, each with optimization enabled and disabled.

The ordinary fixtures do not need to rerun the independent execution ingress:
`Prepared::run_with_host_options` in `src/compiler/driver.rs` directly calls
`hir_eval::run_with_host_options_prevalidated`. The public
`hir_eval::run_with_host_options` in `src/runtime/engine/host.rs` first calls
`hir::validate`, then invokes that exact same prevalidated evaluator. Every
ordinary fixture still validates its graph once before execution, and the graph
is borrowed immutably throughout both runs. Repeating admission before executing
the same immutable graph adds no distinct semantic observation. Entry-point
agreement belongs to the selected CLI/resource/interface witnesses; forged-HIR,
provenance, ownership and independent admission qualification remain in their
existing dedicated suites.

| Removed repeated process property | Permanent surviving witness |
| --- | --- |
| Element and rank environment conversion | `resource_limits::host_element_policy_can_lower_and_raise_the_collection_ceiling` and `host_rank_policy_applies_to_logical_shapes_including_empty_shapes` |
| Memory and work conversion; completed effects before faults | `resource_limits::memory_and_work_limits_fault_before_executing_later_statements` |
| Exact bit, numerical iteration and logical depth conversion | The existing named `resource_limits` bit-budget, numerical-budget and depth-limit tests |
| Frame-limit scope and root accounting | `resource_limits::lexical_frame_ceiling_counts_root_and_preserves_effect_prefix` |
| Console byte limits and output prefix | Named `semantic_policy` input/output byte-budget tests, including zero, atomic whole-line admission, exact boundaries and completed effects before a later fault |
| Invalid or unknown settings and repeated overrides | Named `semantic_policy` conversion tests; existing invalid CLI-policy tests remain intact |
| Per-fixture parser and HIR acceptance | Compile-once preparation and independent HIR validation for every retained fixture |
| Optimized/generic semantics, typed failures, first fault and work/resource limits | Every original equivalence fixture and assertion, now comparing structured errors as well as rendered diagnostics |

Local module graphs, cwd-dependent filesystem fixtures, host capabilities,
process arguments/environment/PID, CLI metrics and invalid CLI configuration
already use separate explicit helpers; those contracts remain there. The Actio
execution-ownership, cancellation, forged-HIR and host-observation qualification
families are unchanged. Thread launches and retained in-process executions must
still be included in measured timing; fewer subprocesses alone do not establish
a performance improvement.
