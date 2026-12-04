# P.VI.05 — Statistics consolidation

This bounded first step gives statistics one permanent owner:
`tests/data/statistics.rs`. It replaces `statistica.rs`, `statistica_dense.rs` and
`statistica_momenta.rs`, with semantic groups for descriptive statistics, dense
layouts, and probability/randomness. All 17 tests survive. This step does not
claim to complete the programme's wider numeric, array and mathematical review.

## Assertion mapping

Names below are relative to the old file and the new `statistics` module.
Unchanged names retain their complete assertions, sources, limits and route
policies unless the table describes an explicit transformation.

| Previous owner / test | New owner / disposition |
| --- | --- |
| `statistica::checked_statistics_preserve_exactness_and_accept_rank_one_views` | `descriptive`, unchanged |
| `statistica::prelude_and_legacy_namespace_statistics_keep_their_checked_contracts` | `descriptive`, unchanged; exact decimal results and deliberately different legacy sample/population SD remain explicit |
| `statistica::categorical_frequency_is_stable_and_modes_preserve_values` | `descriptive`, unchanged |
| `statistica::incorrect_dense_rank_is_not_flattened_silently` | `dense_layouts`, unchanged |
| `statistica::distributions_and_rng_keep_typed_failures_and_versioned_reproducibility` | `probability_and_randomness`, unchanged |
| `statistica::rng_preflights_output_work_even_when_no_random_words_are_needed` | `probability_and_randomness`, unchanged, including `FLUX_MAX_WORK=100` and output before the fault |
| `statistica::opaque_probability_and_rng_types_cross_exported_module_interfaces` | `probability_and_randomness`, unchanged multi-file public interface witness |
| `statistica::probability_iteration_limit_remains_a_host_diagnostic` | `probability_and_randomness`, unchanged, including `FLUX_MAX_NUMERIC_ITERATIONS=1` |
| `statistica_dense::dense_statistics_read_contiguous_offset_and_strided_values_without_flattening` | `dense_layouts`, one expected contiguous summary anchors equality laws for offset and strided summaries; covariance and weighted-mean expectations retained |
| `statistica_dense::dense_statistical_ties_return_the_original_representation` | `dense_layouts`, unchanged; direct output assertions retain decimal spelling and tie representatives |
| `statistica_dense::dense_rank_validation_still_precedes_probability_and_pair_length` | `dense_layouts`, unchanged competing-fault fixtures |
| `statistica_dense::covariance_of_one_dense_alias_does_not_admit_two_boxed_input_buffers` | `dense_layouts`, unchanged benchmark source and `FLUX_MAX_MEMORY=300000` ceiling |
| `statistica_momenta::momenta_checked_description_defines_empty_population_and_quantile_semantics` | `descriptive::description_defines_empty_population_and_quantile_semantics`, unchanged assertions |
| `statistica_momenta::momenta_reals_keep_exact_binary64_moments_without_altering_existing_statistics` | `dense_layouts::description_preserves_exact_binary64_moments_across_dense_layouts`, unchanged assertions |
| `statistica_momenta::momenta_grouped_record_keeps_group_order_and_existing_layout` | `descriptive::grouped_description_preserves_group_order_and_record_layout`, unchanged benchmark source and expected group order |
| `statistica_momenta::momenta_does_not_replace_guarded_exact_centering_with_raw_sums` | `descriptive::description_centers_exact_inputs_within_the_admitted_bit_limit`, unchanged `FLUX_MAX_EXACT_BITS=4` |
| `statistica_momenta::momenta_merges_full_and_partial_real_chunks_in_the_public_operation` | `descriptive::description_merges_full_and_partial_real_chunks`, unchanged 513-element boundary |

The dense layout law computes each of the same three summaries once. It replaces
two copies of a long expected result with explicit equality to the independently
specified contiguous result. The independent reference checks mean, population
variance, median, tied ranks, rolling minima, lag and differences. Covariance and
weighted mean still have explicit expected values. Decimal representation tests
continue to compare text directly: numerical equality alone would not establish
that contract.

The exact-centering fixture intentionally survives alongside the ordinary
constant-population summary. Their input values overlap, but only the former
admits four-bit exact arithmetic. Deleting it would lose a separate resource
contract. Rank errors also remain separate from probability and pair-length
errors to retain first-fault evidence.

## Protected scope and remaining work

The shared `support::semantic::equivalent` harness independently verifies each
graph and compares optimized/generic results for these fixtures. Selected public
interface and resource tests qualify agreement between execution routes. No
memory, work, iteration or exact-bit limits were relaxed. The grouped and dense
covariance benchmark fixtures remain unchanged. Independent numerical oracles,
array representation tests, native-kernel instrumentation, VM ownership tests
and release performance thresholds are untouched.

There were no identical executions safe to delete within these three files.
The measurable immediate reduction is three historical integration modules to
one semantic family; executed fixture count remains unchanged. Future P.VI.05
work should review numeric and array families assertion by assertion and retain
external mathematical oracles, signed-zero/empty-axis witnesses, exact-overflow
boundaries, aliasing and resource limits before considering additional deletion.

```sh
cargo +1.85.0 test --locked --test data statistics
```
