# Second tranche — runtime execution contracts and CLI ownership

The mixed `tests/tooling/cli.rs` previously launched a Flux process to inspect
runtime allocation, lexical-frame, capture and VM counters. Fourteen tests now
belong to `tests/data/runtime_execution.rs`. They use the public checked-runtime
interfaces and typed `ExecutionMetrics` fields directly. No production source
changes are required.

The fixture helper parses and prepares each source once, then reuses its admitted
graph with explicitly selected backend, optimisation, work, depth, exact-bit and
frame policies. It runs inside the existing scoped 8 MiB semantic worker. Each
execution receives fresh host input and output; backend/frame scopes are entered
inside that worker. Success reports retain typed counters and measured work.
Failure reports retain the complete diagnostic, including source, category,
originating span and message, together with all output before failure. Cutoff
trials use the uninstrumented runtime entry point.

## Assertion map

All names below are formerly under `tooling::cli` and now under
`data::runtime_execution`.

| Former test | Surviving test and contracts |
| --- | --- |
| `testimonium_uses_compact_scalar_witnesses_without_reinterpreting_rows` | `compact_scalar_witnesses_preserve_structural_rows`: identical source/output and exact closed/compact/structural instance counts under both policies |
| `testimonium_dispatches_compact_builtin_constructor_heads` | `compact_builtin_constructor_heads_do_not_dispatch_structural_instances`: identical constructor output, three compact frames and no structural dispatch under both policies |
| `applicatio_uses_inline_argument_bundles_and_elides_only_transient_scalar_prefixes` | `inline_argument_bundles_elide_only_transient_scalar_prefixes`: exact allocation-elimination counts, output and success/failure at the final charged work unit |
| `locus_direct_scalar_recursion_uses_slots_without_symbol_or_parent_search` | `scalar_recursion_uses_slots_without_symbol_or_parent_search`: eight-frame ceiling, exact buffer reuse, no symbol/parent search and original slot-read/output assertions |
| `locus_preserves_captured_shadowed_locals_and_match_stages` | `captured_shadowed_locals_preserve_match_stages`: identical source/output; generic and optimised policies replace repeated calls through CLI aliases |
| `captura_reclaims_unrelated_locals_of_escaping_named_callables` | `escaping_named_callables_reclaim_unrelated_locals`: original captured callback fixture, exact environment/reclamation assertions, successful optimised frame ceiling and generic refusal at that ceiling |
| `captura_preserves_ready_and_deferred_aliases_across_actions_and_escapes` | `ready_and_deferred_aliases_survive_actions_and_escapes`: complete original output under both policies |
| `captura_agrees_for_transitive_and_aggregate_aliases` | `transitive_and_aggregate_aliases_preserve_captures`: complete original output under both policies |
| `vocatio_matches_partial_captures_and_elides_wide_argument_buffers` | `partial_captures_elide_wide_argument_buffers`: original indirect-call fixture, exact VM call/partial/tail counts, work equality, call preparations and buffer-elimination equation |
| `transitus_c02_inline_scalar_kernels_preserve_metrics_and_every_work_cutoff` | `inline_scalar_kernels_preserve_ownership_and_every_work_cutoff`: exact VM image/HIR refusal counts, scalar/buffer guarantees, equal work, complete fault/output agreement at **every** positive work cutoff |
| `transitus_c02_inline_scalar_keeps_left_widening_failure_before_right_zero` | `inline_scalar_left_widening_failure_precedes_right_zero`: both exact-bit policies and original full fault-origin fragments, backend agreement and absence of effects |
| `transitus_c03_borrows_exact_small_calls_but_keeps_partial_application` | `borrowed_small_calls_preserve_partials_ownership_and_every_limit`: every original exact call, capture, partial, buffer and HIR ownership count; all positive work cutoffs and depths 1–8 retain complete fault/output and success-boundary agreement |
| `vm_captura_executes_owned_and_linked_captures_and_compact_instances` | `vm_captures_preserve_owned_linked_and_compact_instance_evidence`: all four original fixtures, both policies, observed and unobserved execution, complete expected output and exact capture/compact/decline counts |
| `vm_captura_keeps_exact_fault_origin_and_no_effect_replay` | `vm_capture_fault_origin_does_not_replay_effects`: complete backend diagnostic equality, original prior output and division-by-zero assertion under both policies |

The historical names in this map identify original evidence; their instruction
and allocation assertions have not been relaxed or retired. The former
`FLUX_REGISTRUM=0/1` runtime comparisons select `Hir`/`Preview` explicitly; strict
`--backend hir/vm` comparisons select `Hir`/`Vm` explicitly. This preserves the
distinction between mixed preview execution and verified VM ownership.

## Public interface coverage retained

CLI tests still own opt-in metrics rendering, phase fields, profile schema,
stdin/argument forwarding, nonzero status, authored diagnostics, effects,
argument/shape guards, native-callback headroom and explicit environment/backend
selection. In particular, the existing metrics opt-in test proves that enabling
observation does not replay effects or change checked work, and still checks
failure agreement. The `registrum` interface cases continue exercising both
CLI routes, optimisation settings, work/depth limits and environment selection.
Backend-audit, syntax-policy and example route witnesses remain separate.

`run-hir` is the checked-input CLI alias over the selected backend. Repeating
that alias for every runtime cutoff did not establish a separate runtime
property. The alias/argument/configuration contracts remain in CLI tests; the
entire runtime cutoff domain remains in the new suite. This tranche does not
remove independently admitted HIR verification tests.

## Workload evidence

The fourteen moved tests now launch zero Flux subprocesses and create no source
temporary directories. They retain their meaningful policy and input domains,
while avoiding repeated source admission for each budget. CLI command building
and tab-separated counter parsers are replaced by one runtime helper and typed
field assertions, reducing combined source rather than merely moving it.

From the previous source loops, their successful workload was
`113 + 2*(S0 + S1 + B0 + B1)` Flux invocations, where `S0/S1` are the observed
scalar-kernel work totals and `B0/B1` the borrowed-call work totals under the two
optimisation policies. This formula is a static loop calculation, not tracing.
The two exhaustive transition tests still execute every corresponding cutoff
in process. Measured command timings and process counts belong in the tranche's
measurement receipts; the formula alone is not an elapsed-time claim.

Validation is the targeted `runtime_execution` family, the remaining CLI tests,
the default and generic-policy all-target checks, formatting and strict Clippy.
No new test claims that the VM cutover or release performance gates are complete.
