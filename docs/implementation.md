# Flux implementation guide

The [language reference](specification.md) is normative. This guide maps
the Rust crate and records how to verify and measure changes.

## Compiler and runtime

The frontend discovers local and imported callable arities before parsing
prefix operands. A `name/N =>` declaration uses that arity in both direct
and tacit contexts. Tacit parsing distinguishes branch and function positions;
grouping and indentation delimit nested applications without type-directed
operand discovery. The frontend lowers these forms to hygienic ordinary
functions. Captures are eager, forks evaluate all branches before curried
application, and tacit conditionals keep only the selected branch under
evaluation. Stable syntax IDs attach types and selected operations to
occurrences. Reused metadata must also match declaration and pattern
offsets. Matching expression IDs alone is insufficient.

Inference checks rank-one schemes, numeric domains, shapes and schemas.
Local binding dependencies use resolved symbol IDs, not names. A shared
iterative strongly connected component pass orders dependencies before their
users. Inference keeps recursive groups monomorphic while checking their
bodies and applies the value restriction when generalizing completed groups.
Declaration-site environments and dependency-ordered checking do not change
the runtime's source order for local initializers and effects.

Nominal record templates are keyed by lexical declaration identity. Inference
and HIR substitute the ordered actual arguments simultaneously into declared
field types; runtime table and codec layouts never inspect example rows.
Monomorphic layouts keep their shared representation. Equality and hash
capabilities use a worklist over nominal templates. Each summary either rejects
the class or lists required parameter positions; constructor-local variable IDs
are never expanded recursively. HIR admission reuses the same derivation
against its own metadata, including for first-class operations.

The `rec` operations share ordinary inference for direct and first-class uses.
HIR admission checks that path constructors and restrictions have an authored
named selector, not just a matching function type. Runtime accessors retain
only the validated label path; updates copy the records along that path and
share unaffected payloads. A row tail is always a suffix, so a merge cannot
append named fields after an unresolved left tail.

Measure forward and reverse local dependency chains with a locked release
build. The specimens have no script entry or runtime calls.

```sh
python3 -B benchmarks/phases.py target/release/flux --runs 3 --local-dependencies
```

To profile offside declarations and nested tacit prefix trees separately
from runtime calls, use `--tacit-layout` with the same command. Measure
the parser phase rather than treating the total as parser time.

Only admitted typed HIR executes, in scripts and the REPL. It carries
checked calls, lifts, closures and lexical error scopes. The combined
`!^{ ... }` block lowers to ordinary action and fallible nodes, with
checked unit-action propagation. Before import discovery and arity scanning,
the offside translator uses original token spans to supply zero-width
delimiters and separators. It runs separately for each source file and
submitted fragment; retained tokens keep their authored byte offsets. The
parser, inference and HIR do not need a second set of block operations.

The formatter renders authored tokens, not the translated punctuation.
Explicit source uses parser ranges for vertical alignment; offside source
keeps authored margins and line breaks. Offside formatting checks both raw
lexemes and the translated stream after adjusting harmless spacing.

Dictionary literals have their own ordered expression in the AST and HIR.
Admission verifies key and value witnesses for every pair, `hash` evidence
(including empty input), and strict bottom propagation. The evaluator builds
an insertion-ordered payload plus a temporary, budgeted membership index
using the same canonical keys as grouping. It checks each key before calling
the evaluator for its value; it does not evaluate a vector of pairs eagerly.

## Source architecture

A single crate implements the checked interpreter, library and tooling.
Paths in this table are relative to `src/`.

| Directory | Ownership |
| --- | --- |
| `compiler/{syntax,resolve,types,infer,hir}` | Parsing and source identity, lexical resolution, types and inference, typed lowering and admission |
| `core` | Built-in registry, shared primitive and lifting contracts, standard error constructors |
| `runtime/{engine,host,value}` | Checked execution, host capabilities, values, comparison and structural keys |
| `runtime/{array,numeric,table,relational}` | Dense and column storage, numerical kernels and plans, ordered table shortcuts |
| `stdlib` | Library domains; dispatch and host services remain in the runtime |
| `diagnostics`, `api`, `cli`, `tooling` | Source diagnostics, public entry points, CLI, REPL and formatter |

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
| `FLUX_MAX_MEMORY` | 268,435,456 | Bytes of admitted live payloads, frame storage, indices and instrumented scratch |
| `FLUX_MAX_WORK` | 1,000,000 | Shared logical work for evaluation, native algorithms and admitted optimized kernels |
| `FLUX_MAX_EXACT_BITS` | 1,048,576 | Exact numeric result size in bits |
| `FLUX_MAX_NUMERIC_ITERATIONS` | 100,000 | Instrumented numerical iteration ceiling |
| `FLUX_MAX_DEPTH` | 128 | Evaluation depth, 1–128 |
| `FLUX_MAX_FRAMES` | 100,000 | Simultaneously retained lexical frames, including the root |
| `FLUX_MAX_INPUT_BYTES` | Unset | Cumulative admitted script input, in wire bytes |
| `FLUX_MAX_OUTPUT_BYTES` | Unset | Cumulative admitted script output, in wire bytes |

Optimized execution is the default (`FLUX_OPTIMIZE=1`). With
`FLUX_OPTIMIZE=0`, typed execution keeps dense views and uses row-backed
tables. Both obey logical limits; differing physical storage can make
one fail a tight memory budget. The live ledger covers dense and table
buffers, literal and native aggregate backings, record labels, runtime text,
wide numeric limbs, exact ranges, lexical frame slots, and binding and type
evidence maps. Leases
follow the allocation through aliases, views, packed columns and derived row
values. An independently owned copy takes a separate lease.

A selected sequence rest pattern can share an admitted slot-only backing when
at least half its capacity stays visible and the hidden prefix has no heap
payload. Other tails copy; controlled runs retain their cancellation checkpoints.
Views and copies charge the same logical work. Resource failures stay fatal,
including allocation failures reached inside typed CSV or JSON decoding.

This ledger is not a process RSS cap. Some small owner/optional boxes,
intermediate native-library allocations, compiler/host allocations
and allocator overhead are outside accounting. Exact aggregate memory for
untrusted hosting requires a separate process limit. Existing algorithm,
source and I/O bounds still apply.

Work units estimate logical effort, not elapsed time. The checked evaluator,
native loops and committed packed plans debit the same per-execution budget.
Admitted wide arithmetic adds deterministic word-size and product costs and
preflights temporary storage separately from its result lease. Metered string
and structural operations account for UTF-8 byte blocks and visits; stable sort
charges a deterministic length and key-size estimate after keys are evaluated.
Speculative plans decline dynamic string comparisons they cannot charge at the
original operation. Inline scalar arithmetic retains its existing charge.

Embedded hosts can set the same independent frame cap using
`FrameLimit::new(n)?.during(|| run_with_existing_options())`; the setting is
scoped to direct executions in that closure. A runtime entered reentrantly by
a host callback starts with its own defaults unless separately configured.

Checked saturated user calls in supported tail positions advance the
executor without accumulating return frames. Callees and operands still
evaluate in their original order, and transitions pay the logical work
charge. Synchronous calls release newly created frames only when their
checked result cannot retain local state. Anonymous functions and suspended
blocks use the root directly when validated HIR proves they need no local
bindings or active type evidence. Escaping captures, lexical failures, and
other uncertain values keep their environments. Potentially retained nominal
or environment-bearing inputs count against depth even
if they do not grow. Opaque recursive native callbacks and actions also
have a bridge guard relative to host entry; it is not an OS stack-size
probe, and embedders must provide ordinary native stack headroom. Sum constructors
check at most 256 traversable aggregate levels before retaining recursive
data; that internal safety guard is separate from evaluation depth.

Apply byte caps to a host execution with `IoLimits::during`; zero is valid
and unset caps retain the individual format limits. Reentrant calls use a
separate policy and counters. Metering covers script stdin and file inputs,
printing and file writes. It excludes source/module loading, REPL prompts
and host-generated reports. The byte ledger counts admitted bytes even if
later decoding fails. Known-size output checks room before touching the
destination; Arrow and Parquet write into private staging and do not publish
an over-budget result. Bytes already sent to an output sink or private staging
are not refunded. Host quota failures are fatal, not typed I/O outcomes.

Ordinary printing renders once into a bounded, tracked staging buffer before
sending a line. Printing checks UTF-8 byte work and a separate 256-level
nesting bound without materializing nested intermediate strings. Interactive
rendering and diagnostic
formatting are separate; native scalar digit formatting and some external
codec scratch remain outside the ledger.

Hosts may pass a shared `CancellationToken` to `run_with_host_cancellation`.
`CancellationToken::with_deadline(Instant)` sets a monotonic deadline. Both
stop at checked checkpoints with a fatal diagnostic. Completed effects remain
visible; a synchronous host call already blocked in I/O cannot be interrupted.
Controlled execution uses the checked generic paths. The in-process limits
do not restrict filesystem capabilities, native memory or CPU by themselves;
use process-level isolation when loading untrusted scripts.

### Script resource profiling

`flux profile FILE [-- ARGS...]` executes once with the normal stdout and exit
status. On successful execution it reports work, tracked live/peak/cumulative
bytes, retained and peak lexical frames, peak expression depth, and admitted
input/output bytes to stderr. Hosts can request the same counters with
`run_with_host_resource_metrics`. Classified memory categories are cumulative
reservations at the indicated allocation sites; they are not category peaks
or process RSS. `flux phases` retains its existing timing/counter protocol.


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

## Tables and queries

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
still precede typed conversion failures. CSV input is eager.

Query nodes retain checked row types, ordered layouts and stage spans.
Materialization follows dependency order and reuses eager semantic
fallbacks. Column predicates may be lowered from a restricted total HIR
subset; field-only projection/filter fusion requires proof of slots,
logical work and depth. No rewrite crosses arbitrary callbacks, partial
arithmetic, joins or external I/O. Native grouped summaries share
Statistica's checked operations and use host limits, not a fixed row cap.
`query.explain` inspects logical plans without running them; `df.describe`
summarizes a materialized table. See the
[language reference](specification.md#deferred-queries-and-table-analytics)
for the current operations.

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
cargo test --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release
```

Integration targets are `compiler`, `language`, `data`, `tooling` and
`examples` (`cargo test --locked --test NAME`). The
[example harness](../examples/README.md#inputs-and-verification) exercises
ordinary and strict HIR with both policies in isolated directories.

Only checked HIR runs current Flux programs. The retired opt-in
`legacy-oracle` Rust feature and its API were for tests, not production.
For before/after verification, build a locked release from the
[pre-cleanup typed baseline](https://github.com/roelchristian/flux-lang/tree/cbb2e915087f7d6437d7e5e9d572430d640426dc)
as `BEFORE`. The same Git tree preserves the old oracle, historical
measurements and their replay instructions.

```sh
python3 -B benchmarks/differential.py BEFORE target/release/flux --typed-oracle
python3 -B benchmarks/numerical_equivalence.py BEFORE target/release/flux
python3 -B benchmarks/algebra_oracle.py target/release/flux --rounds 48
python3 -B benchmarks/tabula_ii_oracle.py target/release/flux --cases 2 --exchange
```

The numerical gate compares status, stdout and the first diagnostic
and span across both typed modes, with independent expectations.
Use `--cases 0` for just its fixed cases. The
[exact oracle](../benchmarks/exact_numeric_oracle.py) covers integers,
rationals and decimals. CI runs numerical equivalence, Algebra and Tabula II
smoke checks on Linux. Their oracles do not collect performance timings.
The Tabula II oracle's optional `--pyarrow` mode requires PyArrow for
an independent interchange check; ordinary runs need only Python.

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
python3 -B benchmarks/statistica_oracle.py target/release/flux --rounds 16
```

The oracle checks prelude statistics, exact and approximate summaries,
probability tails and regression in both typed modes.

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

[Instrumenta](../benchmarks/instrumenta.py) checks piped transcripts for
progressively larger loaded environments. Measurements include load,
repeated static queries and output; they are not isolated compiler or
runtime kernel timings.

## Performance

Run the Python entry points from the repository root with locked release
binaries. The shared [process support](../benchmarks/common.py) supplies
environment handling and CLI execution; the [paired runner](../benchmarks/paired.py)
supplies checked sampling for [Machina](../benchmarks/machina.py) and
[Tabula](../benchmarks/tabula.py). Those reports identify the binaries
by SHA-256 and record applied settings, wall time and Linux peak RSS
when available. They clear inherited `FLUX_*` overrides, check results and
exclude warmups from measured samples.

Wall samples include process startup, checking, Flux-side setup and output.
Python fixture preparation and result validation are outside the timer.
Optional `--phases` samples record separate CLI-reported times: parsing
includes module loading, and evaluation includes setup and output.
Neither is kernel-only. Match compiler, platform, workload, policy, limits
and repeats across arms. A cutoff is not a timing.

Use `BEFORE` from the [verification baseline](#verification) or another
locked release with the same supported workload.

```sh
python3 -B benchmarks/machina.py BEFORE target/release/flux --compare-generic --phases \
  --groups dag --elements 1000 --runs 3
python3 -B benchmarks/tabula.py BEFORE target/release/flux --rows 8192 --runs 3 \
  --native --generic --phases
```

Use `--help` to choose workloads or opt in to larger runs with explicit
budgets. The [benchmark directory](../benchmarks) also contains standalone
compiler, tacit, relational and REPL timings and independent correctness
oracles. Compare like workloads; a construction or projection timing does
not measure an unrelated kernel.
