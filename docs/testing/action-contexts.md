# P.VI.06 — Action contexts

The permanent observable contracts from `effectus.rs`, `effectus_order.rs` and
`effectus_wrappers.rs` now live in `tests/data/action_contexts.rs`. The suite owns
raw and nominal action application, traversal, collection, recovery, replay,
cancellation and typed failure boundaries. Fourteen test functions remain; the
three historical modules become one semantic family.

The movement preserves all assertions except one redundant result-application
subcase, mapped below. The generic/optimized execution helper and explicit host
observations remain in use.

| Former source | Surviving tests in `action_contexts` |
| --- | --- |
| `effectus` | `apply_result_keeps_the_first_failure_and_replays_only_reached_effects`; `optional_actions_force_only_reached_work_and_do_not_unwrap_callback_payloads`; `collect_preserves_failure_and_never_reaches_later_prebuilt_actions` |
| `effectus_order` | `optional_application_short_circuits_after_callable_effects_and_replays`; `optional_application_preserves_an_action_returned_by_the_callback`; `collecting_suspended_actions_replays_only_the_prefix_through_failure`; `cancellation_during_composed_collection_cannot_be_converted_to_absence_or_typed_failure` |
| `effectus_wrappers` | All seven original functions, with their original names and assertions |

The former
`typed_failure_and_absence_short_circuit_action_application_but_still_replay`
function combined a result-function failure witness with optional application.
Its result subcase constructed `bad_fn`, partially applied the first-class
`ap_result` operation, then forced the result and asserted that the function's
failure prevented the argument action's output. The surviving
`apply_result_keeps_the_first_failure_and_replays_only_reached_effects` test
already partially applies the same first-class operation to `funcs 0b`, forces
it with `argument 0b`, and asserts that only the function's output and first
failure appear. It additionally covers argument failure, success and repeated
forcing. The redundant declarations, force and expected output line were
removed from the mixed test. Its optional-function effects, skipped argument,
successful callback and replay assertions remain under the new, narrower name.

The independently observed host-open prefix, cancellation diagnostic and output
before cancellation are unchanged. The `actio`, `actio_ii` and `actio_control`
qualification families remain intact: their execution ownership, HIR admission,
grants, cleanup and cancellation evidence is distinct from semantic examples.
