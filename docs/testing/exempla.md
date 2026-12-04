# P.VI.08 — Examples corpus

Baseline: `b174e44e76b60b4f2216bdaf46ddd76be99978f7`.

The ordinary corpus test keeps every executable example and its manifest contract.
It executes every entry once with the optimized production backend. Eight named
interface witnesses also check admission without effects and execute both CLI
routes with optimization enabled and disabled. The complete admission/execution
matrix remains an ignored qualification test; extended CI invokes it explicitly.

| Previous assertion | Surviving owner |
| --- | --- |
| Manifest entries are unique executable paths within the example tree, with expected output | `every_public_example_runs_with_its_manifest_contract` |
| Every Flux source is an executable or an imported library reachable from the manifest | Same ordinary corpus test, using the module graph |
| Expected stdout, status, diagnostics, stdin and arguments | Every entry's production execution; representative and exhaustive route matrices use the same verifier |
| Expected files, absence of unexpected files/directories and overwrite rejection without mutation | Every production execution; all manifest reruns retained; representative and exhaustive matrices reuse the same verifier |
| Admission emits no output and writes no files | Eight ordinary route witnesses; every entry in the extended matrix; dedicated calibration absent-input/static-shape test retained |
| Optimized/generic and default/`run-hir` agreement | Eight ordinary route witnesses and every entry in the extended matrix |
| Every source passes `fmt --check` | `public_example_sources_are_canonically_formatted`, using the same import-aware `format_path` and `modules::read_fragment` APIs as the CLI |
| Formatter CLI argument handling and file non-mutation | Existing `tests/tooling/layout.rs` checks |
| Blank line between comment blocks and code | Removed: no execution or formatter contract |

The ordinary witnesses are selected for separate interface properties, rather
than language-feature breadth:

| Entry | Property |
| --- | --- |
| `basics/hello.flx` | Basic executable admission and output |
| `io/arguments.flx` | Host arguments after CLI separator |
| `io/streams.flx` | Piped input, empty lines and CRLF |
| `modules/callables/demo.flx` | Local module imports |
| `mathematics/dense-views.flx` | Dense optimized/generic execution |
| `io/fallible-action-pipelines.flx` | Effect ordering and typed early failure |
| `applications/exact-analytics/analytics.flx` | Relative CWD, runtime inputs, output file and overwrite refusal |
| `tables/monitoring.flx` | Output before overwrite failure and preservation of the existing file |

The test requires every named witness to remain registered, so removing or
renaming an example cannot silently reduce the matrix.

## Workload accounting

For the baseline manifest (143 executables, 174 Flux sources, three rerun
contracts), the former successful corpus traversal launched **901** Flux
processes: 143 admission, 572 execution, 174 formatting and 12 rerun invocations.
The new ordinary traversal launches **184**: 143 production, three production
reruns, eight admission, 24 extra representative executions and six extra
representative reruns. Formatting launches no processes. This is a **79.6%**
reduction for this traversal. These are exact loop-derived counts on success,
not traced process measurements or a claim about the entire suite's speed.

The exhaustive qualification test launches 727 processes (143 admission + 572
execution + 12 rerun). It does not repeat formatting. The separate calibration
rejection tests and other examples-target modules are outside these counts.

## Validation commands

```sh
cargo +1.85.0 test --locked --test examples corpus
cargo +1.85.0 test --locked --test examples corpus::every_public_example_preserves_its_contract_across_execution_routes -- --ignored --exact
```

Both commands must pass when changing execution routes, optimizer behavior,
example host inputs/effects or corpus verification. See `TESTING.md` for CI tiers.
