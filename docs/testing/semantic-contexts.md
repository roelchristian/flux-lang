# Context and scalar semantic helpers — second tranche

Baseline: `05535ca` (the merged first Probatio VI tranche).

This change removes local CLI execution matrices for source-only semantic
fixtures. It retains every test name, authored source, expected result, fault
fragment and explicit resource limit in the affected modules.

| Previous work | Surviving contract |
| --- | --- |
| `monad_laws::in_both_policies`: default/`run-hir` × optimized/generic subprocesses | `support::semantic::equivalent`: one prepared source graph, independent HIR verification followed by optimized/generic execution through the prepared interface, exact stdout/status and failure evidence |
| `monas_ii::accepted`: repeated `check`/`hir` plus both executions under both policies | Shared semantic admission/verification and two in-process executions, retaining optimized/generic coverage; selected public-interface qualification owns ingress agreement; all exact context, traversal, branch-selection and replay outputs remain |
| `monas_ii::fatal`: both execution routes under both policies | Same shared execution matrix, with the original effect prefix, fault fragment and element ceilings |
| `contextus_values` importing its helper from `specialised_arrays` | Direct shared semantic ownership; all cumulative element/memory/work failures, first-fault assertions and success results remain |
| `numerics::strict`: admission plus two CLI runners | `Script::accepts`, which prepares and executes the unchanged source in process with the suite's selected optimizer policy |
| `relations::strict`: admission/HIR rendering plus two CLI runners | `Script::accepts` for the same eight source-only fixtures; exact order, duplicate matches, compound-key/signed-zero behavior, schemas and outputs remain |

The six monad and two Monas II compile-error CLI witnesses are unchanged. The
monad host-open trace, cancellation after the first read, raised-origin and
propagation-span tests are unchanged. `contextus_values` keeps its direct
structured-diagnostic tests. No file-backed fixture or effectful filesystem
case is routed through a source-only helper: numerical I/O and relational
calibration, CSV effects and overwrite protection keep their explicit hosts and
CLI assertions.

The shared semantic helper compares complete observations across its entry
points and policies. Resource ceilings are supplied explicitly rather than
inherited through process environment mutation. Per-fixture CLI admission
rendering belongs to the representative interface/resource qualification matrix;
it is not repeated by these ordinary semantic successes.

At this baseline, eight monad semantic fixtures launch 32 CLI processes, six
Monas II success fixtures launch 48 and eight Monas II runtime failures launch
32. Their conversion removes 112 launches. The eight `numerics::strict` and
eight `relations::strict` fixtures remove a further 24 and 32 launches,
respectively: 168 loop-derived launches altogether on successful traversal.
These are local source-loop counts, not process tracing or total-suite timing
claims. `contextus_values` benefits from the shared helper conversion; its
counts belong to that helper's census and are not added again here.

Validation targets are `cargo test --locked --test data` filtered by
`monad_laws`, `monas_ii`, `contextus_values`, `numerics` and `relations`.

## Callback and tail scale qualification

Four existing large executions remain under their original names as ignored
scale qualification. Tier II and Tier III run each by exact name; see
`TESTING.md` and the extended workflow. Ordinary CI retains the following
resource evidence rather than relying on an unbounded reduction in input size:

| Preserved scale witness | Ordinary resource witness |
| --- | --- |
| `urgent_callback_frames::a_hundred_thousand_curried_fold_steps_fit_the_default_work_budget`: 100,000 curried fold inputs, exact `5000050000` output, 16-frame cap | Existing `curried_scalar_collection_callbacks_keep_bounded_frames_and_preserve_work`: 10 versus 1,000 inputs for fold/scan/reduce, both callback forms and both policies; exact 8/7 work increments per item, unchanged retained/peak frames, curried peak at most 5 and at most one above n-ary, 16-frame cap |
| `tail_execution::checked_tail_calls_reuse_scalar_activations_through_lexical_closures_and_tuple_apply`: original 100,000 mutual-tail source/output, depth 12, memory 8,192, work 3,500,000 | `checked_tail_calls_reuse_scalar_activations_under_tight_limits`: same source structure at 1,024 iterations under the same limits |
| `tail_execution::synchronous_callbacks_do_not_pin_locally_promoted_call_frames`: original 120,000 FOLD inputs, element cap 120,000, frame cap 16, memory 10,000,000, work 5,000,000 | `synchronous_callbacks_release_promoted_frames_under_tight_limits`: identical callback and limits with 1,024 inputs and corresponding element cap |
| `tail_execution::synchronous_callback_frames_stay_bounded_without_reducing_logical_work`: 100 versus 120,000 FOLD inputs, both policies, original memory/work predicates | `synchronous_callback_resource_law_is_bounded_at_commit_scale`: the same factored predicate at 100 versus 1,024 inputs |

Both FOLD metric scales assert the exact `15 * (large - small)` logical work
increment, unchanged retained frames, at most three retained frames, per-run
memory ceiling `48*n + 16*1024`, work ceiling 5,000,000, and additional tracked
peak bytes at most `48*(large - small) + 16*1024`. They use the identical FOLD
declaration and metric helper, so the scale qualification cannot drift into a
weaker check. The 100,000 mutual-tail source is byte-identical after factoring.

The curried profile helper now obtains `ResourceMetrics` through the typed
prepared API, with a 16-frame scope and the same exact stdout/status assertions.
Each source graph is prepared once and executed once per optimization policy.
Stored results establish policy equality once, replacing six repeated opposite-
policy executions across the three operations. Its 30 CLI profile invocations
become 24 in-process metric executions; profile text rendering remains covered
by the dedicated CLI profile tests.

No first-fault, lexical payload, callable accumulator, nested callback, standard
embedding stack-abort isolation, cancellation or minimum resource-boundary
witness is moved or removed by this tier change. Only the four explicitly
listed scale cases become ignored in ordinary runs.
