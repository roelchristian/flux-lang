# Flux implementation guide

The [language reference](specification.md) is normative. This guide maps
the Rust crate and records how to verify and measure changes.
The [design and development philosophy](philosophy.md) governs language design
and development.

## Compiler and runtime

Only admitted typed HIR executes, including in the REPL. Layout gives
each file or REPL fragment zero-width tokens anchored to authored bytes
before import discovery and arity scanning. The lexer cannot produce
layout item boundaries. After resolving imports, the parser indexes
normalized delimiters and solves pending lexical call widths and bare
aliases iteratively, respecting sequential value shadowing.
See the [tacit rules](specification.md#tacit-function-algebra) for
arity evidence, scoped holes and evaluation order.

Tacit bodies lower to hygienic functions; `!^ =>` lowers to ordinary
action and fallible nodes with checked unit-action propagation. Stable
syntax IDs associate occurrences with types and operations; reuse also
checks declaration and pattern offsets. The formatter uses authored
tokens and parser ranges and validates both raw and translated streams
when changing offside whitespace.

An iterative SCC pass orders resolved dependencies. Recursive groups
are monomorphic during checking; subsequent generalization applies the
value restriction without changing initialization or effect order.

Compiler type expansion has independent admission limits: at most 16,384
nodes per expanded type and expansion depth 128. The checker walks the
substitution graph before copying a type or instantiating a nominal template,
so a short sequence of aliases cannot allocate an exponentially growing
type tree. Exceeding either limit produces a type-checking diagnostic;
runtime resource options do not change these compiler limits.
Tuple and record builders admit each member before copying it, and function
builders admit their complete curried arrow chain before construction. These
are per-type limits, not a cumulative compilation budget or a cap on total
compiler resident memory. Source size, the number of separately admitted
types and other compiler structures can still increase compilation memory.

Nominal templates use lexical identity and simultaneous substitution of
ordered arguments. Runtime layouts use checked types, never sample rows;
monomorphic layouts keep their shared representation. Equality and hash
summaries either reject the class or give required parameter positions,
without recursively expanding constructor-local type variables. Inference
and HIR admission share the derivation.

For `rec` path constructors and restrictions, HIR requires an authored
named selector even at a matching function type. The runtime retains its
label path, copies updated records and shares unaffected data. A row
tail is a suffix; merging cannot append labels after an unresolved tail.

Dictionary literals carry ordered entries in AST and HIR; admission
checks key/value witnesses, hash evidence even when empty, and strict
bottom propagation. Evaluation uses a budgeted membership index and
grouping's canonical keys, checking each key before evaluating its value.

The [lazy stream](specification.md#lazy-sequences-and-bounded-batches-fluxus)
cursor is private to the runtime. Immutable plans retain checked callbacks
and backing leases, while traversal-local limits and buffers are independent
for every consumer. The cursor iterates upstream-to-downstream and drains
partial batches in that order at a take boundary or end-of-input.
Callback frames follow the usual checked escape rules; terminal folds
reclaim each synchronous callback scope once its accumulator is frame-free.
Plan destruction is iterative even when another plan is enclosed in a
captured aggregate.

## Source architecture

A single crate implements the checked interpreter, library and tooling.
Paths in this table are relative to `src/`.

| Directory | Ownership |
| --- | --- |
| `compiler/{syntax,resolve,types,infer,hir}` | Lexing, layout, parsing and source identity; lexical resolution, types and inference; typed lowering and admission |
| `compiler/modules.rs`, `compiler/driver.rs`, `compiler/driver/inspection.rs` | Source loading and compiler orchestration; checked inspection shares the driver's pipeline |
| `core/registry`, `core` | Built-in catalogue; shared primitive and lifting contracts and standard error constructors |
| `runtime/{engine,host,value}` | Checked execution, host capabilities, values, comparison and structural keys |
| `runtime/{array,numeric,table,relational}` | Dense and column storage, numerical kernels and plans, ordered table shortcuts |
| `stdlib` | Library domains; dispatch and host services remain in the runtime |
| `api` | Host-facing checks and execution for paths and in-memory source |
| `diagnostics`, `cli`, `tooling` | Source diagnostics, CLI and REPL, formatter, help and migration |

The crate root reexports the embedding API, including `check`, `eval`,
`parser`, `semantic` and `builtins`. The compiler, host API, and registry
declare their modules in their owning directories. The public paths do
not encode the internal directory structure.

Source, file-graph, formatter and REPL admission use the same canonical
`SyntaxPolicy::default()`. Embeddings can explicitly select
`SyntaxPolicy::Historical` through the corresponding `*_with_syntax`
entry points. Use `run_source_with_options_and_syntax` or
`run_path_with_options_and_syntax` when both syntax and execution
resources require configuration. `RuntimeOptions` does not select syntax,
and the CLI's historical environment switch is not read by the Rust API.
Raw token and comment tooling does not admit a program: `lexer::lex`
retains historical token boundaries for compatibility tools.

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

### Explicit evidence and closed relations

Universalia checks optional method arities in nominal schema annotations
and lowers their values to the same checked callable fields as ordinary
records. A method reference does not name or search a registry of user
instances: regular name resolution and type checking validate the
chosen evidence. Nominal identities remain lexical, including imports.

The exact division relation quantifies independently over exact operand
domains when indicated by capability evidence. HIR admission rechecks
the selected result element domain, operand capability obligations and
collection lift. The evaluator still executes the ordinary rational
division primitive using its checked result type.

Unary constructor variables are a kind distinct from ordinary and row
variables. A complete type carries a saturated head occurrence and its
payload. A checked head binds an approved unary slot only. Result and
explicit Result actions hold their error type fixed; an owner-declared
nominal slot retains every other argument as part of lexical identity.
These arguments participate in occurs checks, generalization, matching
and evidence substitution. Runtime leases fixed argument data and
specialization entries, and never selects an instance from value tags.

A source contextual instance registers role-specific callables under a
lexical nominal owner. Inference checks callable signatures, and HIR
admission independently validates owner, prerequisites, arity, signature
and the pinned method. The compiler derives the required transitive
closure of root callables from checked targets; this includes the possible
targets of abstract evidence. It rejects reachable eager values, then
preinstalls only admitted callable shells without reordering initializers.
Concrete dispatch pins a source method; generic dispatch uses the checked
lexical constructor evidence and the immutable method table.

Fold and traversal source evidence is independent of the effect. A source
traversal authors its own decomposition and reconstruction, but needs the
separate `traversal` effect capability to use the ordered native kernel.
The registered tree delegates callbacks to that kernel, preserving
left-to-right order, failure cutoffs and replay. Neither the type contract
nor a passing law test is permission to reorder computation.

### Checked function modifiers

Modifiers lower through the same hygienic curried-function path as
composition. Rank and outer reuse dense kernels; iteration checks an
endomorphism and meters work and cancellation before each call.
Sequence window operators stage admitted slices before mapping, and the
window modifier targets the same operation. The dense qualified form
composes a window view with rank mapping.

Inference chooses the concrete contextual operation, lowering resolves
the alias, and HIR rejects unresolved aliases. The runtime does not
infer a context from values.

### Checked text rendering

The parser lowers template fields to internal direct calls and assembles their
text pieces with the checked string reduction. These operations are not
referenceable builtins. The checker evaluates a field in a pure typing context
and requires a concrete scalar after numeric defaults and overload resolution.
HIR admission rechecks the scalar/result boundary and requires constant,
bounded width and precision operands. Reusing the script scalar spelling does
not charge the host output budget or grant I/O privileges to a template.
Formatting accounts for text copies, padding and wide-number conversion before
allocating, and reuses immutable string storage when no adjustment is needed.

## Runtime policy

Hosts pass `RuntimeOptions { resources, optimize }` with a
`ResourcePolicy` to `run_source_with_options`, `run_path_with_options`,
or a prepared program's `run_with_host_options` or
`view_with_host_options`. Use `FrameLimit::new(n)?.during(|| run())`
and `IoLimits::during` for the independent frame and byte caps.
Options validate per run; reentrant executions start with their own
defaults unless configured, and restore the caller's policy on exit.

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
| `FLUX_MAX_INPUT_BYTES` | Unset | Cumulative admitted input wire bytes |
| `FLUX_MAX_OUTPUT_BYTES` | Unset | Cumulative admitted output wire bytes |

CLI caps are decimal integers within the host representation. Byte caps
allow zero; unset retains individual format limits. Other caps are positive.
A host quota failure is fatal, including allocation failures during CSV or
JSON decoding; it is not a typed I/O result.

### Live memory, work and frames

Optimized execution is default (`FLUX_OPTIMIZE=1`). The checked generic
reference (`FLUX_OPTIMIZE=0`) keeps dense views and uses row-backed tables.
Typing, order and logical budgets agree; a tighter physical cap may admit
one layout but not another.

The ledger covers dense, table and aggregate backings, labels and text,
wide numeric limbs, exact ranges, and frame slots, bindings and type maps.
An allocation keeps its lease through aliases, views, packed columns and
derived rows; owned copies take separate leases. A sequence rest pattern
can share slot-only backing if at least half its capacity remains visible
and the hidden prefix has no heap payloads. Otherwise it copies, including in controlled
runs, without changing the logical charge.

Work estimates effort, not time: evaluation, native loops and committed
packed plans debit the same budget. Wide arithmetic adds deterministic
word-size and product costs and preflights scratch separately from results.
String and structural operations count UTF-8 byte blocks and visits;
stable sort estimates by length and key size after evaluating the keys.
Speculation declines dynamic string comparisons it cannot charge in place;
inline scalar costs are unchanged.

[Tail transitions](specification.md#tail-execution) still pay logical work.
Synchronous calls release newly created frames only if the checked result
cannot capture them. Functions and suspended blocks may use the root if
admitted HIR proves no local bindings or active type evidence are needed.
Escaping captures, lexical failures and uncertain values keep environments.
Potentially retained nominal or environment-bearing inputs still count
against depth. Sum constructors have a separate 256-level aggregate guard.
Opaque recursive native callbacks and actions have a host-entry-relative
bridge guard, not an OS stack probe; embedders must supply native stack space.

### I/O, cancellation and isolation

Rust embeddings may use [Potestas host grants](potestas.md) to restrict
which suspended native operations can execute in a single run.

Wire counters cover script stdin, file reads, printing and file writes,
not source/module loading, REPL prompts or host reports. They count
admitted input even if decoding fails, not buffered lookahead or a rejected
EOF probe byte. Bytes already sent to a sink or staging are not refunded.
Known-size writes preflight the byte budget before touching the destination;
Arrow and Parquet stage privately and do not publish an over-budget file.

Print renders once into tracked staging before sending the line, charging
UTF-8 byte work and enforcing a separate 256-level nesting bound.
Interactive previews and diagnostics have separate presentation policies.

Hosts pass a `CancellationToken` to `run_with_host_cancellation`;
`CancellationToken::with_deadline(Instant)` sets a monotonic deadline.
Both stop at checked checkpoints on generic execution paths. Completed
effects remain, and a synchronous blocked host call cannot be interrupted.

Tracked bytes are not process RSS. Small owner/optional boxes, native
library and codec scratch (including some numeric digit formatting),
compiler/host allocations and allocator overhead may escape tracking.
Algorithm, source and format bounds still apply. Use process isolation
for untrusted scripts; runtime limits do not bound native memory, CPU or
filesystem capabilities by themselves.

### Script resource profiling

`flux profile FILE [-- ARGS...]` runs once, preserving stdout and exit
status. On success, stderr reports work, tracked live/peak/cumulative bytes,
retained and peak frames, peak expression depth, and admitted I/O bytes.
Hosts can use `run_with_host_resource_metrics`. Classified memory categories
report cumulative reservations at those sites, not category peaks.

`flux phases FILE` keeps its tab-separated timing protocol.
`FLUX_MACHINA_METRICS=1 flux phases FILE` adds DAG candidate, fused and
replayed counts, work, fused output cells and tracked peak/cumulative
reservations. It does not run the script a second time.

## Array shape refinements

Forma's opt-in shape pass runs after canonical element-type inference. It keys
statements, parameters and direct calls by lexical symbol identity; a
signature's dimension slots are distinct from both type variables and slots of
other lexical declarations. The pass checks result assertions and propagates
facts through a bounded, conservative set of shape-preserving and
shape-transforming operations. Unsupported operations leave dimensions dynamic.
Ordinary programs without a shape annotation skip the pass.

Lowering records annotated input dimensions in HIR apart from rank-independent
element schemes. HIR admission checks the guard against each actual callable
domain and arity. A user callable carries its guard through references and
partial application; each saturated invocation validates all shapes in authored
argument order before allocating its lexical frame. This checks metadata
only, meters work at the argument boundary, does not materialize views, and
does not change numerical reduction order or relax existing runtime checks.
Result facts are source checking evidence, not licenses to elide runtime
array checks or infer types from runtime values.

## Numerical execution plans

The packed DAG planner re-derives its fixed-size instruction and occurrence
graph from checked HIR. It admits concrete real and Boolean elementwise
regions (including checked compact integer-to-real conversions) over ready
immutable inputs. It uses the same trailing-axis broadcast rules as ordinary
evaluation and reads packed views by logical order without replication.
A computed intermediate narrower than the final traversal is declined; it
would otherwise repeat its work. Eligible final-axis sum, all and any
consume fused cells in the original lane order.

Machina IV can include dense `@:` and `arr.map` stages when the callback
is a direct builtin reference or a ready, unbound alias with a proven
same-domain real or Boolean signature. Its scalar operation must be total,
pure and call no other callbacks. Callable operands retain their own work
and checked provenance. Map–map and map–last-axis-reduction avoid
intermediate arrays without reordering arithmetic or performing any
callback speculatively. A lone already-packed real map before an ordered
reduction keeps the materializing path for strided inputs: the measured
extra cost of tiled gathers outweighed saving its temporary array.

The standalone dense map also specializes an unbound user function whose
admitted body consists only of the formal input and up to eight checked
total scalar unary operations. This includes same-domain rank-one
callbacks instantiated to a real or Boolean item; the first cell still
executes the ordinary callback to admit the actual frame, substitutions,
depth and memory. Bulk metering applies only if its observed charge
agrees with the static instruction count and covers all later cells.
Captured value loads, opaque calls and arbitrary closures keep their
existing evaluator; no capture relocation, SIMD or parallel execution
is performed.

Admission checks source order, depth, volume, logical work and live-buffer
headroom before evaluating cells. A failed tentative cell abandons the packed
output and replays ordinary checked stages once, without recursively retrying
the DAG. This preserves the original failing stage and span. Exact wide,
unsupported callbacks, unsafe shapes and other unproven regions use existing
execution paths. Packed matrix multiplication uses independent output-column
panels only after an overflow proof; it never reassociates a dot product.

Machina V specializes checked unbound `#` and natural/integer `+/`
references over already admitted sequence windows, prefixes, suffixes
and blocks. It preserves slice-copy and callback checkpoints; sum still
reduces each slice left to right. Low exact-bit limits, insufficient
native-leaf depth headroom or other callbacks use ordinary mapping.
The shortcut does not fuse across slices or bypass memory admission.

Pair `benchmarks/machina.py` with `benchmarks/machina_iii_oracle.py`;
report materialization reductions and regressions, not just faster workloads.
The `functional` group measures composed maps, ordered reductions with
contiguous and strided inputs, polymorphic scalar callbacks, and a partial
control deliberately kept on the non-fused map path.

### Ordered comprehension stages

Sequence comprehensions use checked sequence map, filter and bind. They
do not opt into dense numeric kernels merely because their callbacks are
numeric. A rewrite must preserve source and callback-construction order,
the materialization boundary between stages, and the admission points for
work and memory. In particular, moving a projection across a full filter
stage can change the first diagnostic even if every successful output
would be the same. The comprehension differential tests pin these
boundaries in both execution modes before any future specialization.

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

Eligible typed CSV reads build columns directly after
[grid validation](specification.md#csv). Eager fallback reuses the
validated text without reopening the file.

Query nodes retain checked row types, ordered layouts and stage spans.
Materialization follows dependency order and reuses eager semantic
fallbacks. Column predicates may be lowered from a restricted total HIR
subset; field-only projection/filter fusion requires proof of slots,
logical work and depth. No rewrite crosses arbitrary callbacks, partial
arithmetic, joins or external I/O. Native grouped summaries share
Statistica's checked operations and use host limits, not a fixed row cap.
See the [reference](specification.md#deferred-queries-and-table-analytics)
for logical inspection and analytics operations.

Arrow and Parquet bound the wire envelope before decoder admission and
build columns when possible, otherwise rows without reopening. Export
atomically publishes the completed staging file without clobbering.
The [IPC stream fold](specification.md#arrow-ipc-and-parquet) admits
one checked wire frame at a time. A successful callback releases newly
created lexical frames if its accumulator cannot keep them.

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
Prefer canonical syntax in new fixtures. Keep historical spellings where
fixtures test compatibility, migration, or run against older releases.

To change the advertised language draft, edit
[`language-release.txt`](../language-release.txt), the opening draft label
in the README and language reference, and the latest numbered changelog
heading. The tooling tests compare those labels against the manifest and
the actual CLI banner. The Cargo package version tracks the Rust
implementation independently.

For before/after checks, build a locked release from the
[pre-cleanup typed baseline](https://github.com/roelchristian/flux-lang/tree/cbb2e915087f7d6437d7e5e9d572430d640426dc)
as `BEFORE`. That tree preserves the retired test-only `legacy-oracle`
feature, its API and the historical measurement replay instructions.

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

The oracle checks exact systems with rationals, and real factorizations
with reconstruction, orthogonality and residuals. See the
[linear and complex contracts](specification.md#linear-algebra-and-complex-numbers-algebra).

### Statistica verification

Regression shares the checked QR implementation; inference reuses
distribution kernels. See the
[statistical contracts](specification.md#statistics-probability-and-inference-statistica)
for numeric domains, accumulation and pure generator states.

```sh
python3 -B benchmarks/statistica_oracle.py target/release/flux --rounds 16
```

The oracle checks prelude statistics, exact and approximate summaries,
probability tails and regression in both typed modes.

## Interactive inspection

The ordinary loader and compiler check a declaration-only REPL
candidate before replacing the accepted snapshot. Reuse checked metadata
only when source and dependency identities match; never retain runtime
frames across HIR generations. Editing and completion belong to the
terminal; piped input uses a plain reader. Previews read logical array
cells and table columns. `:time` separates evaluation from rendering and
can report work and peak tracked bytes. See the
[command and display reference](specification.md#native-environment).

[Instrumenta](../benchmarks/instrumenta.py) checks piped transcripts for
progressively larger loaded environments. Measurements include load,
repeated static queries and output; they are not isolated compiler or
runtime kernel timings.

## Performance

Use locked release binaries from the repository root. Match revision,
compiler, platform, inputs, policy, limits and repeats across arms. The
[paired runner](../benchmarks/paired.py) verifies output, clears inherited
`FLUX_*` overrides and excludes warmups. Reports include binary SHA-256,
settings, wall time and Linux peak RSS when available.

Wall time includes startup, checking, setup and output, but not Python
fixture generation or validation. Phase metrics separate parse (including
module loading) and evaluation (including setup and output); neither is
kernel-only. A cutoff is not a timing.

| Suite | What it measures or checks |
| --- | --- |
| `phases.py --local-dependencies` / `--tacit-layout` | Read the parse phase for dependency chains, offside declarations and nested prefix trees. |
| `phases.py --monas --metrics` | Ordered collection, traversal saturation and the empty-branch cutoff. The two operations need not allocate or charge the same work. |
| `phases.py --p2 --metrics` | Named/tacit inference, forward arity, contextual evidence, action-chain construction versus replay. Compare work only within a workload. |
| `phases.py --context-contracts --metrics` | Direct and generic nominal map and generic Optional. The paired check enforces work parity per fixture. |
| `machina.py` / `tabula.py` | Paired numerical and tabular workloads; use the generic switches to compare execution policies. |

Use `BEFORE` from the [verification baseline](#verification) or a locked
release that supports the same workload. Optional phase measurements and
`--reference` checks are documented by the scripts' `--help`.

```sh
python3 -B benchmarks/phases.py target/release/flux --local-dependencies --runs 3
python3 -B benchmarks/phases.py target/release/flux --context-contracts --metrics --runs 7 --baseline BEFORE
python3 -B benchmarks/machina.py BEFORE target/release/flux --compare-generic --phases \
  --groups dag --elements 1000 --runs 3
python3 -B benchmarks/tabula.py BEFORE target/release/flux --rows 8192 --runs 3 \
  --native --generic --phases
```

The [benchmark directory](../benchmarks) also contains standalone
compiler, tacit, relational and REPL timings and independent correctness
oracles. Compare like workloads and opt into larger runs with explicit budgets.
