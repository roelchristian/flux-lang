# Second tranche — Array ownership and standalone data fixtures

## Source execution

`tests/data/script.rs` now keeps the entry source in memory and creates its
private directory only when a test requests `path`, `write`, `command`, `run` or
`check_hir`. An ordinary `accepts` call on an unmaterialized fixture uses the
public `run_source_with_options` API, selecting the production backend explicitly
and using the shared semantic optimizer options and stack. Compilation still
performs parsing, checking, lowering and verification before execution. Builtin
imports remain supported.

Each such successful acceptance removes four Flux subprocess launches and a
temporary source file, replacing two admissions and two executions with one
checked in-process execution. This is per actual call, not an estimate of the
whole suite. Callsites in loops must be counted at runtime when reporting total
savings.

Materialized fixtures retain their original four-route acceptance matrix. This
preserves local-module loading, source rewrites, working-directory behavior and
host effects. Negative admission uses the shared parser/registry classifier only
for unmaterialized source fixtures with builtin imports. Its public Error
renderer preserves the stored entry filename and source spans. Local, unknown,
invalid-path and explicitly exported module interfaces retain CLI loading and
diagnostics. Explicit `command`, `run` and `check_hir` users are unchanged. No
process-wide cwd or environment mutation implements either shortcut.

The existing imported array signature, exported probability interface and row
module fixtures exercise the materialized path. Existing standalone array,
record, numeric and Unicode witnesses exercise the source path. Public interface
route witnesses remain in tooling and the examples corpus.

## Array assertion ownership

`tests/data/arrays.rs` now owns the array semantic and representation family.
The former `array_calculus.rs`, `array_views.rs` and `nucleus_dense_views.rs`
registrations are removed. The six numeric-kernel tests formerly embedded beside
the `specialised_arrays` helper are also housed in the array family. The old
helper module is removed; every semantic helper caller imports
`crate::support::semantic` directly.

All **37 original test functions** survive with their original names. Semantic
sections provide the following map; names are unchanged below the module path:

| Former source | Surviving assertions in `arrays` |
| --- | --- |
| `arrays.rs` | Construction/ragged input, rank-zero and empty axes, outer ordering, rank-map callback behavior, seeded scans, generic callbacks and decimal scale, stable windows/gather/grade/permutation, static domains, huge-shape rejection, imported array signature, wide/decimal/signed-zero ordering, grade memory ceilings and selector diagnostics |
| `array_calculus.rs` | Dense construction and row-major order, axis reversal/first-class primitives, scalar/trailing-axis broadcasting, numeric capabilities, left folds and seeded ramps, empty/scalar reductions, explicit axis order, axis/shape/overflow precedence, exact contractions, suspended effects and dense powers |
| `array_views.rs` | Chained logical coordinates, empty strides/rank-zero views, strided seed/callback order, first logical fault |
| `nucleus_dense_views.rs` | Native/HIR geometry parity, exact native route event evidence, equal work accounting, one-below-work-budget failure, first dynamic fault and authored source span |
| `specialised_arrays.rs` test bodies | Exact widening, decimal/fraction fallback, wide dot accumulation, signed zero and boolean shape, finite/underflow first faults, nearest-even conversion at integer boundaries |

The duplicated array constructors and runtime-failure helpers are shared. Both
former API spellings retain their fixtures: operator dispatch and `arr` library
calls establish distinct public contracts. Ordinary runtime-domain failures now
use the shared semantic harness: one admission and independent HIR verification,
then optimized and generic execution with identical expected empty output and
diagnostic fragments. The former per-case `check`/`hir`/two-CLI repetitions are
covered by the explicit public route witnesses. Every retained domain fragment
is lowercase and matches the runtime Error text directly; those assertions no
longer depend on CLI diagnostic case conversion. Native qualification, exact
metrics, budgets, authored spans and explicit route cases retain their original
assertions. Moving the repeated `arr` import into the common constructor leaves
the four static rejection programs semantically identical.

A mechanical comparison against `b174e44` verifies that all 37 test names and all
35 raw Flux source literals survive, and that literal resource-policy limits are
unchanged. Every expected output survives. Platform gating on Linux/x86_64 grade
memory contracts also survives. These are assertion-level preservation checks,
not a claim of a formal mutation score.

The four former array files plus extracted numeric test bodies occupied 30,009
bytes (joining separators included); the consolidated source occupies 28,938 bytes. The structural result is one permanent array owner; the shared semantic
execution harness has its own support owner. No array fixture was deleted merely to meet a size target. The substantial
execution saving comes from the shared fixture/harness changes and is measured
separately from source size.

## Validation

```sh
cargo +1.85.0 test --locked --test data
FLUX_OPTIMIZE=0 cargo +1.85.0 test --locked --test data
```

Run the entire data target because `Script` is shared beyond arrays. Native route
and work evidence remains ordinary validation during the VM transition; moving
it into a semantic family does not retire its qualification requirement.
