# Flux implementation guide

The [language reference](specification.md) is normative. This guide maps
the Rust crate and records how to verify and measure changes.

## Compiler and runtime

The frontend discovers local and imported callable arities before parsing
prefix operands. It lowers `name/arity` and tacit functions to hygienic
ordinary functions; tacit captures are eager, and forks evaluate branches
before curried application. Stable syntax IDs attach types and selected
operations to occurrences. Reused metadata must also match declaration
and pattern offsets. Matching expression IDs alone is insufficient.

Inference checks rank-one schemes, numeric domains, shapes and schemas.
Only admitted typed HIR executes, in scripts and the REPL. It carries
checked calls, lifts, closures and lexical error scopes. The combined
`!^{ ... }` block lowers to ordinary action and fallible nodes, with
checked unit-action propagation. The formatter uses source tokens and
parser ranges without changing the token stream.

## Source architecture

A single crate retains its existing public Rust module paths. Paths
in this table are relative to `src/`.

| Directory | Ownership |
| --- | --- |
| `compiler/{syntax,resolve,types,infer,hir}` | Parsing and source identity, lexical resolution, types and inference, typed lowering and admission |
| `core` | Built-in registry, shared primitive and lifting contracts, standard error constructors |
| `runtime/{engine,host,value}` | Checked execution, host capabilities, values, comparison and structural keys |
| `runtime/{array,numeric,table,relational}` | Dense and column storage, numerical kernels and plans, ordered table shortcuts |
| `stdlib` | Library domains; dispatch and host services remain in the runtime |
| `diagnostics`, `api`, `cli`, `tooling` | Source diagnostics, public entry points, CLI, REPL and formatter |
| `legacy` | Separate testing oracle via `legacy-oracle`; never a runtime fallback |

The registry is independent of HIR lowering. The runtime uses checked
evidence rather than source syntax to select execution paths.
Optimizations preserve observable order, logical work and diagnostic
provenance subject to physical memory admission.

## Machina execution

Dense arrays share immutable buffers with shape, strides and offset.
Packed Boolean (one byte per value), compact integer and binary64
kernels walk row-major order and broadcast without copying expanded
inputs.
Transposition, permutation and sections reuse storage; contiguous
reshape can do the same. Wide exact values and decimals use generic
values. Compact exact overflow widens, and contractions retain
multiply-then-add and accumulation order.

Checked `form SHAPE (.. LO HI)` can fill a native signed or unsigned
64-bit buffer directly. Escaping sequences and wide ranges use ordinary
construction. Packed paths also cover selected bare callbacks and
seedless reductions; empty lanes and first-element semantics are
unchanged.

The bounded planner fuses checked same-shape chains: real negation,
absolute value, sine, cosine, arctangent, hyperbolic tangent and identity
`:r`; Boolean complement and conjunction or disjunction with right
literals; and finite real right literals proven total (add/subtract
signed zero, multiply by magnitude at most one, divide by magnitude
at least one). It evaluates the leaf once and charges original stages.
Unsupported layouts or tight memory replay those stages on the same
leaf. Partial operations such as exponential, general pair broadcasting
and arbitrary callbacks are not fused. No SIMD or parallel execution
is implied.

## Tabula execution

Schema and logical row order are independent of storage. Eligible columns
use shared typed buffers, with a validity bitmap for supported nullable
payloads. Wide values, decimals and nested optionals retain their tags;
incompatible layout or per-row field order uses rows. Ranges and reversals
can share columns. Mask selection and noncontiguous groups gather ordered
indices; bare projection keys can group without building rows first.

A checked `df.select` body that constructs a closed named row solely
from direct projections of its parameter can share column payloads
when selecting, renaming, reordering or repeating fields. Ordinary
`.field t` still returns a sequence; projections and row extraction
can materialize values. General callbacks and join ordering are unchanged.

Typed CSV validates the complete textual grid and header, then accesses
retained cells in schema order. Eligible reads build columns directly;
fallback reuses the text without reopening the file. Structure errors
still precede typed conversion failures. Tabula does not stream CSV,
push filters or projections across operations, or provide
`df.explain` or `df.describe`.

## Runtime policy

Rust hosts set `RuntimeOptions { resources, optimize }` with a
`ResourcePolicy` through `run_source_with_options`,
`run_path_with_options`, or a prepared program's `run_with_host_options`
and `view_with_host_options`. Options validate per run; nested execution
restores the caller's policy and accounting on exit. CLI budgets are
positive decimal values within the host representation.

| Environment variable | Default | Budget |
| --- | ---: | --- |
| `FLUX_MAX_RANK` | 16 | Maximum dense rank, 1–16; rank-zero values are supported |
| `FLUX_MAX_ELEMENTS` | 100,000 | Dense dimensions and volume, ranges and bounded table operations |
| `FLUX_MAX_MEMORY` | 268,435,456 | Bytes of tracked dense/column payloads, indices and instrumented scratch |
| `FLUX_MAX_WORK` | 1,000,000 | Evaluation and charged logical kernel work |
| `FLUX_MAX_EXACT_BITS` | 1,048,576 | Exact numeric result size in bits |
| `FLUX_MAX_NUMERIC_ITERATIONS` | 100,000 | Instrumented numerical iteration ceiling |
| `FLUX_MAX_DEPTH` | 128 | Evaluation depth, 1–128 |

Optimized execution is the default (`FLUX_OPTIMIZE=1`). With
`FLUX_OPTIMIZE=0`, typed execution keeps dense views and uses row-backed
tables. Both obey logical limits; differing physical storage can make
one fail a tight memory budget. The ledger is not a process RSS cap:
ordinary sequences, row-backed payloads, allocator overhead, frames and
other uninstrumented allocations are not globally tracked. Algorithm,
source and I/O bounds also apply. Method failures can return typed
errors; a tighter host resource cap can still fail fatally.

## Numerical execution plans

The packed DAG planner re-derives its fixed-size instruction and occurrence
graph from checked HIR. It admits concrete real and Boolean elementwise
regions (including checked compact integer-to-real conversions) over ready
immutable inputs. It uses the same trailing-axis broadcast rules as ordinary
evaluation and reads packed views by logical order without replication.
A computed intermediate narrower than the final traversal is declined; it
would otherwise repeat its work. Eligible final-axis sum, all and any
consume fused cells in the original lane order.

Admission checks source order, depth, volume, logical work and live-buffer
headroom before evaluating cells. A failed tentative cell abandons the packed
output and replays ordinary checked stages once, without recursively retrying
the DAG. This preserves the original failing stage and span. Exact wide,
unsupported callbacks, unsafe shapes and other unproven regions use existing
execution paths. Packed matrix multiplication uses independent output-column
panels only after an overflow proof; it never reassociates a dot product.

`FLUX_MACHINA_METRICS=1 flux phases FILE` adds DAG candidate, fused and replay
counts, logical work, fused output cells, and tracked peak/cumulative
reservations to the existing timing keys. It runs FILE once. Tracked
reservations are instrumented bytes, not process RSS. Pair
`benchmarks/machina.py` with `benchmarks/machina_iii_oracle.py`; report
materialization reductions and regressions, not just faster workloads.

## Deferred and columnar execution

Query nodes retain checked row types, ordered layouts and stage spans.
Materialization follows dependency order and reuses eager semantic
fallbacks. Column predicates may be lowered from a restricted total HIR
subset; field-only projection/filter fusion requires proof of slots,
logical work and depth. No rewrite crosses arbitrary callbacks, partial
arithmetic, joins or external I/O. Native grouped summaries share
Statistica's checked operations and use host limits, not a fixed row cap.

Arrow and Parquet decode checked batches into typed columns when possible.
The readers bound wire envelopes before decoder admission; reference
execution can retain row storage without reopening the file. Export encodes
a private file and then publishes it atomically without clobbering.
The IPC stream fold admits only one checked metadata/body frame before
decode and feeds batches to a pure checked accumulator in order.
Frames are reclaimed after a successful callback when the checked
accumulator type cannot capture an environment.
Tracked buffers are not total process RSS. The supported portable subset
is deliberately narrower than full Arrow or Parquet.

See `benchmarks/tabula_ii_oracle.py` for ordered semantics and failure parity
and `benchmarks/tabula.py --native` for million-row workloads.

## Verification

From the root, with Rust 1.85 or later:

```sh
cargo fmt --all -- --check
cargo test --locked --all-features --all-targets
cargo clippy --locked --all-features --all-targets -- -D warnings
cargo build --locked --release
```

Integration targets are `compiler`, `language`, `data`, `tooling` and
`examples` (`cargo test --locked --test NAME`). The
[example harness](../examples/README.md#inputs-and-verification) exercises
ordinary and strict HIR with both policies in isolated directories.

```sh
python3 benchmarks/differential.py BEFORE AFTER --typed-oracle
python3 benchmarks/numerical_equivalence.py BEFORE AFTER
python3 benchmarks/algebra_oracle.py target/release/flux --rounds 48
```

The numerical gate compares status, stdout and the first diagnostic
and span across both typed modes, with independent expectations.
Use `--cases 0` for just its fixed cases. The
[exact oracle](../benchmarks/exact_numeric_oracle.py) covers integers,
rationals and decimals.

### Algebra verification

Algebra uses admitted domains and logical array views. The oracle
checks exact systems with rationals and real factorizations through
reconstruction, orthogonality and residuals. Mathematical and shape
failures use `linerr`; host exhaustion remains fatal. Complex products
and quotients round each component once from bounded exact intermediates.

### Statistica verification

The checked registry selects numeric domains and argument order. Descriptive
real statistics use exact rational accumulation on stored binary64 values
where applicable; estimates and probability tails remain real.
Pure RNG states never read host entropy. Regression shares the checked QR
implementation; inference consumes the distribution kernels. Numerical
work, result allocations and sampling are limited by the host policy.

```sh
python3 benchmarks/statistica_oracle.py target/release/flux --rounds 16
```

The oracle checks legacy statistics, exact and approximate summaries,
probability tails and regression in both typed modes. Use `--baseline`
when checking the pre-Statistica prelude alone.

## Interactive inspection

The REPL builds candidates with the ordinary loader and compiler. Check
a declaration-only candidate before replacing the accepted snapshot;
static inspection never evaluates it. Reuse checked metadata only for
matching source and dependency identities. Never keep runtime frames
across HIR generations.

The terminal frontend owns editing and completion. Piped input uses a
plain reader. Bounded rendering reads logical array cells and table
columns without rewriting the ordinary script renderer. Time one
evaluation and presentation separately; `flux phases` retains its
existing tab-separated timing keys. `:time` can report logical work
and peak instrumented reservations, not process RSS. Display settings
do not change the host runtime policy.

```sh
python3 benchmarks/instrumenta.py target/release/flux --before FLUX_023
```

The benchmark checks piped transcripts for progressively larger loaded
environments. Measurements include load, repeated static queries and
output; they are not isolated compiler or runtime kernel timings.

## Performance

Use locked release binaries and record compiler, platform, modes and
limits. [Machina](../benchmarks/machina.py) compares dense setup and
kernels; [Tabula](../benchmarks/tabula.py) compares ordered table
workloads. Both check results, clear inherited `FLUX_*` overrides and
report wall time and Linux peak RSS when available. Wall samples include
startup, checking, setup and output. Separate `--phases` samples include
setup and output in evaluation too. Match setup controls and repeat
counts; a cutoff is not a timing.

Substitute paths to the locked releases. The baselines are
[Draft 0.20 (`2e447bd`)](https://github.com/roelchristian/flux-lang/commit/2e447bd2050ea0c80000aea454da3a997c7bd283)
and [Draft 0.22 (`89883dc`)](https://github.com/roelchristian/flux-lang/commit/89883dcb70e83562c1ae970ae7f5de2a329e146d).

```sh
python3 benchmarks/machina.py FLUX_020 FLUX_021 --generic --phases \
  --groups construction dense edge --elements 10000 100000 --runs 7
python3 benchmarks/tabula.py FLUX_022 FLUX_023 --rows 8192 --runs 5 --generic --phases
```

Raise budgets explicitly for larger comparisons. The two large commands
test direct construction or projection, not general kernel throughput.
Do not extrapolate the results to escaping sequences, exact widening,
distinct column inputs or other platforms.

```sh
python3 benchmarks/machina.py FLUX_020 FLUX_021 --phases --groups construction \
  --large --match '^construction-inline-(z|r)-10000000$' --runs 3 \
  --before-env FLUX_MAX_ELEMENTS=10000000 --after-env FLUX_MAX_ELEMENTS=10000000 \
  --before-env FLUX_MAX_WORK=300000000 --after-env FLUX_MAX_WORK=300000000 \
  --before-env FLUX_MAX_MEMORY=1300000000 --after-env FLUX_MAX_MEMORY=1300000000
python3 benchmarks/tabula.py FLUX_022 FLUX_023 --rows 1000000 --large --runs 3 \
  --match '^(wide-setup|project-rename)-' \
  --max-elements 1000000 --max-work 30000000 --max-memory 1500000000
```

Headline medians from locked Rust 1.85 release builds on Linux x86-64,
with three samples per raised-budget arm and five for grouping:

| Checked workload | Drafts | Wall time, ms | Peak RSS, KiB |
| --- | --- | ---: | ---: |
| 10M inline signed range into `form` | 0.20 → 0.21 | 1,087 → 42 | 941,804 → 82,488 |
| 10M inline range with explicit `:r` | 0.20 → 0.21 | 1,407 → 118 | 941,828 → 160,572 |
| Build 1M rows from three shared input columns | 0.22 → 0.23 | 1,177 → 74 | 517,984 → 98,068 |
| Build and project/rename 1M rows | 0.22 → 0.23 | 3,880 → 73 | 1,197,636 → 98,212 |
| Grouped count and sum, 8,192 rows | 0.22 → 0.23 | 11.01 → 5.12 | near startup floor |

The row-backed Tabula arm took 10.73 ms for grouped count and sum.
The 1 ms gap between Tabula construction medians is sample noise,
not a measurement of projection time. Large workloads check sampled
coordinates; the differential gate covers complete smaller outputs.

See [other benchmark tools](../benchmarks) for compiler phases,
relational and tacit workloads, and the
[pinned Draft 0.19 report](https://github.com/roelchristian/flux-lang/blob/66ed3b80cd70514849c8b163251df4812e66d695/docs/implementation.md)
for historical samples and cutoffs.
