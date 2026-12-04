# P.VI.02 — Purgatio

Baseline: `b174e44e76b60b4f2216bdaf46ddd76be99978f7`.

These changes remove duplicate executions and editorial quotas without removing
language, resource or backend qualification guarantees.

| Removed assertion or execution | Surviving coverage and rationale |
| --- | --- |
| `abstractio_ii::ordinary_apply_and_tuple_apply_admit_grouped_computed_callees`: second execution through `Fixture::new` | The same source and expected `(5, 15)` output remain under `Fixture::canonical`. At the baseline, `canonical` delegates directly to `new`; the removed call repeated the identical four CLI invocations. |
| `reference_links::canonical_reference_flux_blocks_are_complete_checked_sources`: minimum of 11 checked snippets | Every existing fenced Flux source still must be nonempty, pass admission without effects or diagnostics, and have a closing fence. Documentation can add, combine or remove examples without satisfying an arbitrary count. |
| `reference_links::canonical_reference_links_existing_registered_examples`: minimum of 12 distinct linked examples | Every discovered local Markdown target still must exist. Every reference link to a Flux example still must resolve to a registered manifest entry. The manifest's corpus test owns example execution. |

The documentary quotas have no replacement numerical assertions: the contract is
the validity of actual content. Filesystem safety, formatter behaviour, retired
CLI rejection, historical migration behaviour and VM transition evidence are not
changed by this cleanup. Further consolidation requires an assertion-level review.

## Validation

Run:

```sh
cargo test --locked --test language ordinary_apply_and_tuple_apply_admit_grouped_computed_callees
cargo test --locked --test examples reference_links
```

The grouped-call fixture retains its exact output assertion, so an incorrect
callee or tuple-spread result remains observable. The link and snippet validation
loops are unchanged; only their bookkeeping for minimum counts is removed.
