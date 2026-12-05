# A tour of Flux

Once Flux is installed, run `flux PATH` from the repository root unless an application
guide gives another working directory.
[Installation](../README.md#quickstart)

## Basics

- Learn prefix calls, then compare explicit and tacit pipelines.
  [Expressions](basics/expressions.flx) · [Pipelines](basics/pipeline.flx)
- Define and call functions with one or several inputs.
  [Tacit functions](tacit/callable.flx) · [Multiple inputs](tacit/nary.flx)
- Build a lazy sequence and take a bounded prefix.
  [Lazy sequences](basics/lazy-sequences.flx)

[More examples in basics](basics/) and [tacit functions](tacit/).

## Mathematics

- Compare exact arithmetic with explicit binary64 conversion.
  [Exact numbers](mathematics/exact.flx) · [Approximation](mathematics/approximation.flx)
- Work with dense shapes and solve an exact linear system.
  [Dense arrays](mathematics/arrays.flx) · [Shape frames](mathematics/shape-frames.flx) ·
  [Exact linear systems](mathematics/linear-systems.flx)
- Compute a weighted summary or run inference with an explicit random stream.
  [Exact summaries](statistics/exact-summary.flx) · [Inference](statistics/inference.flx)

[More examples in mathematics](mathematics/) and [statistics](statistics/).

## Data

- Filter and sort a table, or defer those operations until materialization.
  [Column selection](tables/column-selection.flx) ·
  [Deferred observations](tables/deferred-observations.flx)
- Calibrate station data or write a grouped summary. Monitoring creates `summary.csv` in
  the repository root. [Station report](tables/station-report.flx) ·
  [Monitoring](tables/monitoring.flx)
- Fold rows by key in stable order.
  [Grouped aggregation](modules/abstractiones/grouping-demo.flx)

Find joins, resampling, and missing values in the [table examples](tables/).

## Effects

- Execute a suspended action with `!` and handle typed failure.
  [Fallible actions](io/fallible-actions.flx)
- Compare trying every reading with stopping at the first typed failure.
  [Fallible action pipelines](io/fallible-action-pipelines.flx)
- Keep both the primary and cleanup failures when finalizing an action.
  [Typed action finalization](modules/effects/finalization-demo.flx)

Find file operations, action composition, and scoped resources in [I/O](io/) and the
[effects modules](modules/effects/).

## Applications

| Application | Task |
| --- | --- |
| [Exact analytics](applications/exact-analytics/README.md) | Join measurements to a reference and write `findings.csv` in the application directory |
| [Calibration](applications/calibration/README.md) | Calculate exact offsets and write `findings.csv` in the application directory |
| [Concordance](applications/concordance/README.md) | Build a word index and rank frequencies |
| [Meteorology](applications/meteorology/README.md) | Group observations and handle missing readings |
| [Astronomy](applications/astronomy/README.md) | Cross-match catalogues by a compound key |
| [Demography](applications/demography/README.md) | Calculate population change and exact regional shares |

## Inputs and verification

```sh
flux examples/io/arguments.flx -- report 2026
printf 'first\n\nlast\n' | flux examples/io/streams.flx
```

Use a clean copy for file-writing examples. See working directories, inputs, expected
outputs, and file checks in the [manifest](manifest.json).

Use `flux check PATH` to validate an example. `cargo test --locked --test examples` runs
the full manifest in isolated directories and checks a representative set across execution
routes and optimization settings. CI qualification runs the full route matrix.
[Testing policy](../TESTING.md) · [Runtime limits](../docs/implementation.md#runtime-policy) ·
[Benchmarks](../benchmarks/README.md)
