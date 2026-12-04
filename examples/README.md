# A tour of Flux

Run [Hello](basics/hello.flx) from the repository root:

```sh
cargo run --locked -- examples/basics/hello.flx
```

Once [installed](../README.md#quickstart), use `flux PATH`. Run from the
repository root unless an application says otherwise. See
[inputs and verification](#inputs-and-verification) for fixtures and writes.

## 1. Read and write prefix expressions

Start with [expressions](basics/expressions.flx) and [pipelines](basics/pipeline.flx).
The operator comes first and sets the operand count. Indentation organizes
scope bodies and can continue long prefix expressions.
[Offside bodies](../docs/specification.md#restricted-offside-syntax) give
statements, guards and pipeline stages a common margin without computational
braces or trailing semicolons. The [station report](tables/station-report.flx)
uses arrows for nested records and braces for comma-delimited inline data.
Browse [basics](basics/) for guards, collections and reductions.

## 2. Compose and reuse functions

Start with [direct tacit functions](tacit/callable.flx): `sq => * . .`
squares its one input. Bare callable bodies and holes can infer higher
arity; use an explicit suffix such as `/2` to fix it.
The [multiple-input example](tacit/nary.flx) also shows counted application
with `@@2`. The pipeline tutorial contrasts compact `|(...; ...)` stages using
`$` with a reusable offside tacit pipeline of unary stages. Then compare
[constants and identity branches](tacit/combinators.flx),
[multiple inputs](tacit/nary.flx) and [captures and partial application](tacit/partial.flx).
[Projection](tacit/projection.flx) composes field access in compact and
vertical forms; [generalized forks](tacit/generalised-forks.flx) combine
several branches. [Collections](basics/collections.flx) and
[seedless reduction](basics/sequence-calculus.flx) illustrate contextual
callbacks. [Derived reductions](tacit/derived-reductions.flx) uses a field
projection inside a sum, scans inclusive balances and lifts addition over
optional adjustments. [Lazy sequences](basics/lazy-sequences.flx) replays a
bounded Fibonacci prefix and groups it into batches.
[Calculated types](tacit/calculus.flx) shows expected types and later uses
settling overloaded calls without conversions.
[Explicit interfaces](tacit/universalia.flx) reuse one checked callable over
container types with explicitly selected implementations.
[Unary constructor polymorphism](tacit/genus.flx) reuses one checked
declaration with optionals, sequences, results and suspended actions.
[Algebra witnesses](modules/algebra/monoid-demo.flx) select addition or multiplication
explicitly, collect pure Writer logs, and accumulate independent validation errors.
[Operatoria](tacit/modifiers.flx) composes reusable modifiers, contextual
application and traversal, and rank-sensitive array computations.
[Contextual choices](tacit/contextual-choices.flx) traverses ordered sequence
choices, introduces exact values into contexts, and combines optional and
fallible observations without manually extracting their payloads.
[Moving summaries](tacit/windows.flx) apply a callback to each full
overlapping window and compare sequence windows with axis-qualified cells
in a literal dense array.
[Sequence neighborhoods](tacit/neighborhoods.flx) compute prefix, suffix,
and block totals, including the short final block.

[Functions](basics/functions.flx) contrasts direct calls, named parameters
and `@ f x` for function values. [Trees](basics/trees.flx) contrasts direct
pattern clauses with an explicit match over a named parameter.
[Record paths](basics/record-paths.flx) uses a sequence pattern and a
composed accessor to correct one nested field in a sample. See
[modules](modules/) for checked exports, or
the [tacit reference](../docs/specification.md#tacit-function-algebra)
for input selection and evaluation order.

## 3. Choose a numerical domain

Compare [exact integers and decimals](mathematics/exact.flx) with
[binary64 conversion](mathematics/approximation.flx). Browse
[mathematics](mathematics/) for rounding, combinatorics, polynomial evaluation
and numerical methods.

### Dense arrays and linear algebra

Start with [dense arrays](mathematics/arrays.flx), then try a transposed
window in [dense views](mathematics/dense-views.flx). Apply window cells to
paired sensor frames with `@:[1 1]` and convolve a signal in
[Tensor](mathematics/tensor.flx).
Compare scalar dot products, matrix multiplication and rank-zero results in
[symbolic tensor products](mathematics/matrix-products.flx).
[Shape frames](mathematics/shape-frames.flx) demonstrates bounded result
arithmetic, separate frames and one declared broadcast relation. Move on to
[matrix contraction](mathematics/matrix-contraction.flx),
[explicit semiring contraction](modules/algebra/contraction-demo.flx) and its
[empty and ordered cases](modules/algebra/contraction-edges.flx),
[numerical plans](mathematics/numerical-plans.flx),
[exact linear systems](mathematics/linear-systems.flx) and
[real least-squares fitting](mathematics/least-squares.flx).
[Batched mathematics](mathematics/batched/demo.flx) uses trailing rank cells
for means and determinants, then explicitly traverses and stacks the
matrix results of inverse, solve and QR.

[Bratu](mathematics/bratu.flx)
checks Chebyshev differentiation against a cubic, then finds and verifies both
solution branches with a bounded Newton iteration. [Hamiltonian](mathematics/hamiltonian.flx)
compares a dense contraction with matrix-free stencil application and
checks an analytic eigenpair of a small coupled oscillator.

## 4. Analyse structured observations

[Exact analytics](applications/exact-analytics/README.md) joins measured values
to a typed reference, builds a checked decimal matrix, and explicitly writes a
report.

[Column selection](tables/column-selection.flx) filters by a mask, renames checked
fields and sorts explicitly. [Open rows](tables/open-rows.flx) let one function
work across schemas. Browse [tables](tables/) for joins, duplicate keys and
missing values, then [statistics](statistics/) for distributions and grouping.

[Deferred observations](tables/deferred-observations.flx) filters and
sorts a deferred query in a compact pipeline, then materialises it with
`#:`. [Monitoring](tables/monitoring.flx) builds a flat grouped summary
with `=:/[.station]{…}` and explicitly writes the same CSV report.
[Resampling](tables/resampling.flx) illustrates a tolerance-bounded as-of join.
The station report calibrates filtered measurements and flags any that
reach a configured limit.

### Statistica

Start with [exact weighted summaries](statistics/exact-summary.flx).
[Distributions and streams](statistics/distributions-and-streams.flx)
shows a probability mass, a continuous CDF, and sampling with explicit
reusable state. [Regression](statistics/regression.flx) checks a fitted
intercept and slope and recovers from rank deficiency.
[Weighted regression](statistics/weighted-regression.flx) leaves a zero-weight
outlier out of the fit and its degrees of freedom. [Monte Carlo](statistics/monte-carlo.flx)
consumes explicitly seeded draws with an ordered streaming fold.
[Inference](statistics/inference.flx) checks a t test, an analytic mean
interval, and a reproducible percentile bootstrap.

## 5. Execute effects and handle failures

[Fallible actions](io/fallible-actions.flx) shows how `!` executes an action and
when a failure propagates.
[Fallible action pipelines](io/fallible-action-pipelines.flx) contrasts trying
every reading with stopping on the first typed failure.
[Optional action pipelines](io/optional-action-pipelines.flx) makes the same
contrast for absence. [Composed actions](io/composed-actions.flx) uses
`!<…>` contexts for short-circuiting traversal and deferred recovery.
[Tacit contexts](tacit/contexts.flx) also chains stages using a monadic
pipeline. Compare
[optional values](library/optionals.flx) with
[typed results](library/results.flx), then browse [I/O](io/) for CSV and system
examples or [library](library/) for text, dates and JSON.

## 6. Run a complete application

| Application | What to look for |
| --- | --- |
| [Calibration](applications/calibration/README.md) | Exact offsets, duplicate keys and a report that refuses overwrites |
| [Concordance](applications/concordance/README.md) | Alphabetical word index and stable frequency ranking |
| [Meteorology](applications/meteorology/README.md) | Grouped observations, validation and missing readings |
| [Astronomy](applications/astronomy/README.md) | Cross-matching two catalogues by a compound key |
| [Demography](applications/demography/README.md) | Population change and exact regional shares |

## Inputs and verification

```sh
flux examples/io/arguments.flx -- report 2026
printf 'first\n\nlast\n' | flux examples/io/streams.flx
```

Use a clean copy of the repository for file-writing examples. Monitoring
creates `summary.csv` at the root; the files example creates
`corpus_files/note.txt` there; calibration creates `findings.csv` in its own
working directory. The [manifest](manifest.json) records inputs, expected
outputs and no-overwrite checks. Examples generally use compact canonical
spelling. The ones teaching explicit function values, paths, computed
shapes or pipeline inputs retain their expanded forms.

Use `flux check PATH` to check without executing. Compare the optimized and
reference-backed modes of the typed runtime:

```sh
flux run-hir examples/tables/column-selection.flx
FLUX_OPTIMIZE=0 flux run-hir examples/tables/column-selection.flx
```

Fixtures use default budgets. To adapt an example for larger input, raise
[host limits](../docs/implementation.md#runtime-policy) explicitly:

```sh
FLUX_MAX_ELEMENTS=1000000 FLUX_MAX_WORK=5000000 \
  flux run-hir examples/mathematics/dense-views.flx
```

This changes limits, not the fixture size. Consult the
[benchmark guide](../docs/implementation.md#performance) for measurements.

`cargo test --locked --test examples` runs the manifest in isolated directories,
in ordinary and strict HIR modes with optimization on and off. Source
libraries are checked through their consumers. See the
[language reference](../docs/specification.md) for the rules behind the examples.
The [benchmark suite](../benchmarks/README.md) documents runtime
measurements; canonical-versus-expanded regressions belong to the test suite.

[Textus literals](library/text-literals.flx) combine raw and multiline text,
typed formatting, interpolation, and explicit Unicode normalization.

[Ordered aggregation](modules/abstractiones/aggregation-demo.flx) combines independent summaries in a single ordered fold. See the [witness contract](modules/abstractiones/aggregation.md).

[Mergeable summaries](modules/abstractiones/mergeable-demo.flx) use explicit ordered chunk merges for an exact mean. See the [merge contract](modules/abstractiones/mergeable.md).

[Grouped aggregation](modules/abstractiones/grouping-demo.flx) folds rows in stable key and input order. See the [grouped contract](modules/abstractiones/grouping.md).

[Running and rolling aggregation](modules/abstractiones/running-demo.flx) finishes each prefix state and restarts a fold per full window.

[Reader and State](modules/effects/reader-state.flx) demonstrates reusable pure effects and the two observable orders of state and typed failure.

[Context transformers](modules/effects/transformers.flx) uses explicit Optional and Result policies over checked outer contexts.

[Typed action finalization](modules/effects/finalization-demo.flx) preserves primary and cleanup failures. See the [finalization contract](modules/effects/finalization.md).

[Composable acquisitions](modules/effects/acquisition-demo.flx) chains dependent resources with reverse release order and complete typed cleanup outcomes. See the [acquisition contract](modules/effects/acquisition.md).

[Lazy stream windows](basics/stream-windows.flx) request only complete overlapping windows.
