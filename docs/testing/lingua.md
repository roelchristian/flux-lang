# P.VI.04 — Bounded semantic consolidation

Baseline: `b174e44e76b60b4f2216bdaf46ddd76be99978f7`.

This first consolidation gives formatter round-trip and text contracts enduring
owners and removes verified sources of repeated semantic work. It does not
attempt to classify all historical language families.

| Previous owner or assertion | Surviving owner and guarantees |
| --- | --- |
| `tooling/derivatio.rs::canonical_formatter_distinguishes_named_derivatives_from_plain_punctuation` | `tooling/formatter_round_trip.rs::named_derivatives_remain_distinct_from_plain_punctuation` retains the exact source, significant spellings, formatter idempotence and exact original/formatted output. |
| `tooling/elevatio.rs::formatter_preserves_lift_suffix_and_compact_prefix_application` | `tooling/formatter_round_trip.rs::lift_suffix_and_compact_prefix_application_preserve_meaning` retains the exact source, significant spellings, formatter idempotence and exact original/formatted output. |
| Duplicated formatter assertion harnesses | A shared `assert_round_trip` helper owns all three properties; two separately named tests preserve attributable failures. Neither fixture is removed. |
| `consolidatio_brevitas::axis_bounds_diagnostics_match_the_qualified_operation_in_both_modes` | Renamed to `axis_bounds_diagnostics_match_the_qualified_operation_under_both_policies`; its body and assertions are unchanged. |
| `language/consolidatio_brevitas.rs::compare` repeated default execution through `Fixture::accepts` | The explicit generic/optimized loop retains each plain and compact source and its exact output. The optimized iteration uses `RuntimeOptions { optimize: true, ..Default::default() }`, matching the in-process fixture's `PreparedProgram::run_with_host` default options. Both enter `ExecutionBackend::Default`, run with empty stdin/arguments and `FsInput`, and now explicitly assert zero status. The file-backed module/import witness remains separate and unchanged. |
| `tooling/canon.rs::legacy_standard_deviation_is_not_a_stat_sd_alias` | `data/statistics.rs::descriptive::prelude_and_legacy_namespace_statistics_keep_their_checked_contracts` uses the identical `[10000000000000000r 10000000000000002r]` input and retains the exact legacy/modern outputs `?1 1.4142135623730951` and `?1 1`. Its `equivalent` helper retains both CLI runners and both optimization policies, plus admission and HIR introspection. This is a statistics guarantee, so its authoritative owner is the statistics suite. |
| `language/textus_{formatting,interpolation,literals,monoid,unicode}.rs` | `language/text.rs` retains all 20 original test names, fixture sources, expected values and diagnostic boundaries, grouped by present text semantics. Shared imports and execution helpers replace the file-specific harnesses. |
| `textus_literals::script` and the successful UTF-8 literal CLI loop | The original and formatted literal sources and Unicode scalar/non-normalization outputs remain exact assertions through `Fixture::accepts`. Ordinary semantics now execute once in process. The multiline formatting, CRLF payload and documentation-comment preservation assertions remain. All negative CLI source-diagnostic cases remain. |
| `textus_monoid::executions` | The ordinary string identity/callable witness now executes once in process. The three text-size, memory and work failures retain admission followed by both CLI runners under both optimization policies through the shared `canonical_execution_matrix`. Each still checks the exact `before` effect prefix and the original failure reason. |

At the baseline the removed standard-deviation witness launched five CLI
processes. The six standalone `compare` fixtures formerly launched four CLI
processes for each of their plain and compact sources (48 total); P.VI.03 removes
those processes, and this change also removes the resulting twelve redundant
in-process optimized executions. The generic/optimized comparisons and distinctive
cross-feature interactions remain.

The text consolidation reduces five integration source files to one and reduces
their source from 14,158 to 13,007 bytes. It retains all 20 named tests. Beyond the
shared fixture conversion, it removes thirteen direct CLI invocations from pure
text success cases: six from literal source/formatting witnesses, two from the
Unicode witness and five from the ordinary monoid witness. These are static
source-loop counts, not traced totals. Budgeted and negative source cases remain
on their existing routes.

## Validation

```sh
cargo test --locked --test tooling formatter_round_trip
cargo test --locked --test language consolidatio_brevitas
cargo test --locked --test language text::
cargo test --locked --test data prelude_and_legacy_namespace_statistics_keep_their_checked_contracts
```

VM ownership, transition qualification, allocation guarantees and numerical
thresholds are unchanged. The remaining historical families require individual
review before broader reorganization or deletion.
