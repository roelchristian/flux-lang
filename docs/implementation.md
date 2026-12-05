# Flux implementation guide

This guide maps the Rust crate and shows how to check, run, and measure changes. The
syntax and semantics are defined in the [language reference](specification.md).

## Verification

From the repository root, with Rust 1.85 or later:

```sh
cargo fmt --all -- --check
cargo test --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release
```

Run one integration target with `cargo test --locked --test NAME`. The targets are
`compiler`, `language`, `data`, `tooling`, and `examples`. Add tests as modules under
the owning target to reuse its integration binary. Use canonical source for ordinary
fixtures and keep historical syntax in migration and rejection fixtures. The example
harness checks and runs the manifest in isolated directories.
[Example verification](../examples/README.md#inputs-and-verification) ·
[Testing policy and CI tiers](../TESTING.md)

When changing the language draft, update `language-release.txt`, the README and reference
banners, and the latest numbered changelog heading and index. Keep older changelog
anchors. Tooling tests compare the draft label with the CLI banner. The Cargo package
version identifies the Rust implementation. [Language draft](../language-release.txt) ·
[Changelog](../CHANGELOG.md)

Run the numerical, algebra, and interchange checks against locked release binaries. The
numerical gate compares status, stdout, and the first diagnostic and span across
optimization settings. Use `--cases 0` for fixed numerical cases, and `--pyarrow` on the
interchange oracle to use an independent codec.

Compare workloads supported by both binaries. For a historical dialect, use the test
scripts and binaries from the corresponding Git revision.
[Oracle commands](../tests/oracles/README.md)

### Statistica verification

`python3 -B tests/oracles/statistica_oracle.py target/release/flux --rounds 16` checks
prelude statistics, exact and real summaries, probability tails, and regression in both
optimization settings. The real `stat.describe` workspace merges integer counts, sums, and
squares before rounding the mean and population variance. Exact inputs use guarded
centered passes to respect exact-number limits. Regression and inference reuse checked QR
and distribution kernels.
[Statistical contracts](specification.md#statistics-probability-and-inference-statistica)
· [Grouped summary tests](../tests/data/grouped_record_summaries.rs)

## Source architecture

Paths are relative to `src/`.

| Directory | Responsibility |
| --- | --- |
| `compiler/{syntax,resolve,types,infer,hir}` | Lexing, layout, parsing, resolution, type checking, lowering, and independent HIR admission |
| `compiler/modules.rs`, `compiler/driver.rs`, `compiler/driver/inspection.rs` | Source loading, compiler orchestration, and checked inspection |
| `core`, `core/registry` | Builtins, primitive and lifting contracts, and standard error constructors |
| `runtime/{engine,host,value}` | Execution, host capabilities, values, comparison, and structural keys |
| `runtime/{array,numeric,table,relational}` | Array and column storage, numerical kernels and plans, and table operations |
| `stdlib` | Library operations |
| `api` | Host-facing source and path checks and execution |
| `diagnostics`, `cli`, `tooling` | Diagnostics, CLI, REPL, formatter, and help |

Embedders use the public reexports, including `check`, `eval`, `parser`, `semantic`,
and `builtins`. `semantic::prepare*` produces admitted typed HIR, which `Prepared::hir()`
borrows. Admit externally constructed HIR independently. When constructing a parser
`ModuleMember` directly, set `unary_callback_slots` to the exported operand bitset, or
zero if there are no such slots. Normal loading fills it from the declaration.
[Migration workflow](migration.md) · [Admitted execution IR](execution-ir.md)

## Compiler and runtime

Scripts and the REPL execute independently admitted typed HIR. Layout inserts zero-width
tokens at authored offsets. After import resolution, the parser indexes delimiters and
resolves lexical call widths and bare aliases in declaration order. The formatter checks
both raw and layout-expanded token streams before changing offside whitespace.
[Tacit arity and scope](specification.md#tacit-function-algebra)

The lexer, parser, formatter, and help share the static operator catalogue in
`core/morphology.rs`. The parser resolves callable-dependent derivatives using lexical
arity. Hygienic lowering connects source occurrences to checked types and operations with
syntax IDs. An iterative dependency pass checks recursive groups monomorphically, then
generalizes under the value restriction.

The checker limits each expanded type to 16,384 nodes and depth 128 before copying
substitutions or instantiating nominals. Nominal templates substitute ordered arguments by
lexical identity. Inference and HIR admission share the derivation of equality and hash
requirements. Runtime layouts come from checked types.

HIR requires authored selectors for `rec` path construction and restrictions. Record
updates copy the affected path, and open-row merges preserve the unresolved tail as a
suffix. Dictionary admission checks key evidence even for empty literals. Evaluation
checks each key before evaluating its value.

Each lazy stream traversal owns its cursor and buffers. Partial batches drain in upstream
order, and terminal folds release callback frames when their accumulators cannot retain
them. Plan destruction is iterative, including captured plans.
[Lazy stream semantics](specification.md#lazy-sequences-and-bounded-batches-fluxus)

## Machina execution

Dense arrays share immutable buffers with shape, strides, and offset. Transposition,
permutation, sections, and contiguous reshapes can reuse the backing. Packed Boolean,
compact integer, and binary64 kernels traverse logical row-major order and broadcast
without copying expanded inputs. Compact exact overflow widens, and contractions preserve
multiply-then-add order.

Checked `form SHAPE (.. LO HI)` can fill a compact integer buffer directly. Escaping
sequences and wide ranges use ordinary construction. Native packed paths preserve
empty-lane behavior and seedless reduction order.
[Numerical execution plans](#numerical-execution-plans) ·
[Observation contract](observational-equivalence.md)

### Executable IR inspection (Machina VII)

`FLUX_EXECUTABLE_IR=1 flux plan FILE` adds admission and startup information to the static
plan report. Lowering builds private register images from admitted HIR. A separate
verifier checks each image against the source HIR, including lexical ownership, operand
and startup order, types and evidence, register initialization, and source spans. The
report can show a valid startup schedule independently of body eligibility.
[Execution IR](execution-ir.md#principium-09802-root-schedule-inspection) ·
[Backend audit tests](../tests/tooling/backend_audit.rs)

### Registrum scalar execution (experimental)

Use a leading `--backend default|hir|vm` for scripts, `run-hir`, `profile`, `phases`,
and the REPL. When the flag is absent, selection checks `FLUX_BACKEND`, then the
developer preview toggle.

| Selection | Behavior |
| --- | --- |
| `default` | Use HIR in ordinary builds. |
| `hir` | Use the reference evaluator. |
| `vm` | Require independently verified VM ownership. Incomplete startup or root admission fails before authored effects. Later unsupported execution fails at that point. |
| `FLUX_REGISTRUM=1` | Developer preview. With neither explicit selector, verified VM regions can run alongside HIR. |

`run-hir` is a checked-input alias. Use `flux --backend hir run-hir FILE` to select HIR
explicitly. Rust embedders can use `ExecutionBackend::Hir.during(|| prepared.run())` or
`ExecutionBackend::Vm.during(|| prepared.run())`. The thread-local scope restores the
previous choice on return or unwind. Strict VM checks invalid host options and
pre-cancellation before ownership admission, in that order.

The VM shares lexical frames, scalar and native kernels, host grants, and resource checks
with HIR. It records non-tail continuations in the machine and replaces the active window
on tail transfer. VM instructions and kernel counters show where work ran. Establish
whole-program ownership with the route evidence. [Ownership census](transitus-census.md) ·
[Ownership verification](../benchmarks/qualification/TRANSITUS-OWNERSHIP.md)

Verified closed callables use the shared evidence fitter for ordinary type variables.
The VM checks return types against the caller's resolved destination and reads inherited
witnesses from their retained lexical owners. Closed data and callable types share the
compiler's 16,384-node and depth-128 limits. Constructor-polymorphic Map has a separate
Functor proof for Sequence, Optional, and Result.
[Lexical evidence and closed data](consummatio-remediation.md#lexical-evidence-and-closed-data--d-b02-d-b03)

The `vm-only-qualification` build removes the recursive HIR dispatchers and resolves
`default` to VM. See the qualification contract for its tests and the remaining
coverage requirements. [Transitus D](transitus-d.md#structural-qualification-artifact)

### Explicit evidence and closed relations

Nominal method fields use ordinary lexical resolution and type checking. Independent HIR
admission checks the selected exact-division capabilities, collection lift, and result
domain before execution calls the rational primitive.

Unary constructor variables bind a checked unary slot. Result and fallible-action evidence
fixes the error argument. Nominal evidence retains the lexical owner and all other
arguments. Those arguments participate in occurs checks, matching, and specialization.

Contextual declarations register checked role callables under a lexical nominal owner.
Admission checks prerequisites and signatures, computes the callable dependencies, and
rejects reachable eager values. Concrete dispatch pins a method, and generic dispatch uses
the admitted constructor evidence. A source traversal supplies its own decomposition and
reconstruction. The ordered native kernel uses separate traversal effect evidence and
preserves callback order and failure cutoffs.
[Type and evidence judgments](type-evidence.md)

### Checked function modifiers

Modifiers lower through the hygienic curried-function path. Iteration checks an
endomorphism and meters work and cancellation before each call. Dense ranks and windows
reuse view and mapping kernels. Inference selects contextual operations and lowering
resolves their aliases before HIR admission.
[Modifier syntax](specification.md#operatoria-function-modifiers)

### Checked text rendering

Templates lower to internal direct calls and checked string assembly. The checker requires
a concrete scalar for each field, and HIR admission rechecks that type and the constant
width and precision bounds. Text copies, padding, and wide-number conversion are charged
before allocation. This is string construction. Host output is charged when a print action
runs.

### Complex buffers and contractions

Dense complex arrays can pack each pair of binary64 components. If an optional packing
copy exceeds the budget, `form` shares the original cells. Both paths preserve component
bits, including signed zero, and traverse the contraction in the same order. Profile
`tests/fixtures/numerical/complex-empty-matmul.flx` with both optimization settings to compare tracked
allocations on matching output and work.

## Runtime policy

Pass `RuntimeOptions { resources, optimize }` with a `ResourcePolicy` to
`run_source_with_options`, `run_path_with_options`, or the prepared program's
`run_with_host_options` and `view_with_host_options` methods. Set independent frame and
byte caps with `FrameLimit::new(n)?.during(|| run())` and `IoLimits::during`. Reentrant
runs start with their own defaults unless configured and restore the caller's policy on
exit.

| Environment variable | Default | Budget |
| --- | ---: | --- |
| `FLUX_MAX_RANK` | 16 | Maximum dense rank, 1–16. Rank-zero values are supported. |
| `FLUX_MAX_ELEMENTS` | 100,000 | Dense dimensions and volume, ranges, and bounded table operations |
| `FLUX_MAX_MEMORY` | 268,435,456 | Bytes of admitted live payloads, frames, indices, and tracked scratch |
| `FLUX_MAX_WORK` | 1,000,000 | Logical work for evaluation, native algorithms, and optimized kernels |
| `FLUX_MAX_EXACT_BITS` | 1,048,576 | Exact numeric result size in bits |
| `FLUX_MAX_NUMERIC_ITERATIONS` | 100,000 | Instrumented numerical iterations |
| `FLUX_MAX_DEPTH` | 128 | Evaluation depth, 1–128 |
| `FLUX_MAX_FRAMES` | 100,000 | Simultaneously retained lexical frames, including the root |
| `FLUX_MAX_INPUT_BYTES` | Unset | Cumulative admitted input wire bytes |
| `FLUX_MAX_OUTPUT_BYTES` | Unset | Cumulative admitted output wire bytes |

Use positive decimal integers for CLI caps. Byte caps also accept zero, and unset byte
caps leave each format's own bounds in effect. Host quota exhaustion is fatal, including
during CSV or JSON decoding.

### Live memory, work and frames

Optimization defaults to `FLUX_OPTIMIZE=1`. Use `FLUX_OPTIMIZE=0` for the generic policy,
including row-backed tables. Typing, order, and logical budgets agree. Physical memory
admission can differ.

Allocations remain charged through aliases and views. Owned copies take separate leases. A
sequence rest pattern can share backing when at least half its capacity stays visible and
the hidden prefix holds no heap payloads. Wide arithmetic charges by word size and
preflights scratch. Text and structural operations charge byte blocks or visits, and
stable sort estimates work after evaluating the keys.

Tail transitions pay logical work. Calls can release new frames when their results cannot
retain them. For eligible callables and suspensions, admission can use the root directly
or capture ready, frame-free scalar locals by value. Pending bindings, recursion, dynamic
evidence, and opaque graphs keep linked environments. Aggregate sums have a separate
256-level guard. Recursive native callbacks and actions use a host-entry-relative guard,
so embedders still supply native stack space.
[Capture and retention tests](../tests/tooling/cli.rs)

### Indexed lexical frames (Memoria II Locus)

Admission assigns ordered slots for root and local bindings. Authored reads of the current
activation and root use indices. Captures and probes without a source site use lexical
parent links and the admitted symbol table. Slot allocation and binding readiness occur
separately. A verified scalar tail transfer can clear and reuse a matching slot buffer.

Use `FLUX_EXECUTION_METRICS=1 flux phases FILE` for slot reads, fallback lookups, frame
probes, and reused slot buffers. [Lexical-slot tests](../tests/tooling/backend_audit.rs)

### I/O, cancellation and isolation

Use host grants to authorize individual native operations and scoped inputs to attach
cleanup to an acquired reader. [Host grants](potestas.md) · [Scoped inputs](custodia-v.md)

Wire counters cover script stdin, file reads, print, and file writes. Source loading and
host reports are outside the count. Admitted bytes remain charged after decoding failure.
Known-size writes check the byte budget before touching the destination. Arrow and Parquet
stage the output privately before publishing. Print renders once, charges UTF-8 work, and
enforces a 256-level nesting limit.

Pass a `CancellationToken` to `run_with_host_cancellation`, or build one with
`CancellationToken::with_deadline(Instant)`. Cancellation stops at checked checkpoints.
Synchronous host calls finish before execution can stop, and completed effects remain.

Tracked allocations cover admitted representations and instrumented scratch. Native code,
compiler and host allocations, and allocator overhead can contribute additional process
memory. Use process isolation for untrusted scripts. For trusted Linux batch jobs, the
quota wrapper adds CPU, address space, wall-clock, and captured-output limits.
[Linux quotas](process-quotas.md)

### Script resource profiling

`flux profile FILE [-- ARGS...]` runs the script once and preserves stdout and exit
status. On success, stderr includes work, tracked bytes, frame counts, depth, and wire
bytes. Rust hosts can use `run_with_host_resource_metrics`. Memory categories report
cumulative reservations.

`flux phases FILE` reports tab-separated timings. Set `FLUX_MACHINA_METRICS=1` for
numerical candidate, fusion, replay, and allocation counters. Set
`FLUX_EXECUTION_METRICS=1` for interpreter events. Both can report on the same run.
[Measurement procedures](../benchmarks/README.md#interpreting-measurements)

## Callable descriptors

Admission derives a shared signature, formal slots, row metadata, and shape contract for
each callable body. Closures and pending shaped returns share the descriptor. Captures,
applied type instances, and retained partial arguments belong to each runtime value.

The VM can resume selected match and recovery arms or eligible sequence folds after scalar
callbacks. The checked matcher and native fold preserve source order and callback
boundaries. [Continuation tests](../tests/data/continuatio.rs)

### Compact execution evidence (Testimonium, 0.92.03)

Saturated closed calls reuse their signatures without fitting type substitutions. A
declaration-local `EvidenceId` can encode supported primitive types and unary constructor
heads. Richer types use the structural fitter. Both paths keep shape, work, and frame
checks. [Evidence tests](../tests/tooling/backend_audit.rs)

### Checked invocation storage

Checked calls can carry small argument and type lists inline. Escaping partial
applications retain charged immutable prefixes. A closed binary scalar call can avoid
building a transient partial when the descriptor proves its inputs and result. It still
observes both checkpoints in order. A first stage that computes the second stage uses
ordinary curried dispatch. [Call boundary tests](../tests/tooling/backend_audit.rs)

## Array shape refinements

Shape checking follows element-type inference and keys facts by lexical identity. A direct
`arr.get` needs a known coordinate vector and in-bounds dimensions, even without an
authored shape annotation. A fixed-shape named wrapper carries its checked guard through
references and partial application. Saturated calls check argument shapes in source order
before allocating the lexical frame. Runtime bounds checks still apply.
[Shape rules](specification.md#optional-shape-refinements)

## Numerical execution plans

Ready plans derive bounded graphs from checked HIR. Eligible packed inputs, compatible
broadcasting and views, supported total callbacks, and ordered final-axis reductions can
share one output kernel. Admission checks source order, depth, volume, logical work, and
memory before evaluating cells. A failed tentative cell discards its output and replays
checked evaluation without ready speculation to preserve the first failure and span.

When ready admission declines, staged plans can fuse a compatible real or Boolean chain
over one checked input. They evaluate that input once and use it for the ordinary stages
if fusion cannot proceed. Static `flux plan` reports both schedules. Numerical candidate,
fusion, and replay counters describe ready speculation.

Standalone dense mapping can specialize a short checked user callback whose body is a
chain of total scalar unary operations. The first cell uses the ordinary call to verify
resource charges for the remaining cells. Some cardinality and exact-sum windows also
specialize, preserving each slice's checkpoints and reduction order. Use the common
runner's dense and tensor workloads to measure materialization and the independent
oracle to check parity. [Benchmarks](../benchmarks/README.md) ·
[Fusion oracle](../tests/oracles/machina_iii_oracle.py)

### Diagonal geometry

`arr.diag` returns a strided view. Extraction with `lin.diag` returns an owned diagonal
with typed shape failures. `lin.diag` and `lin.eye` share construction geometry and can
build packed results. `lin.trace` checks square shape and sums in logical diagonal order.
Compare tracked bytes and work with `flux profile tests/fixtures/numerical/diagonal-matrix.flx`.
[Diagonal example](../examples/mathematics/diagonal-geometry.flx)

### Ordered comprehension stages

Sequence comprehensions use checked map, filter, and bind. Preserve source and callback
construction order, materialization between stages, and resource admission. Moving a
projection across a filter can change the first diagnostic.
[Comprehension rules](specification.md#sequence-comprehensions)

## Tables and queries

Eligible columns share typed buffers with validity bits for nullable payloads. Wide
values, decimals, and nested optionals retain their tags. Incompatible layouts use rows.
Ranges and reversals can share columns, and masks and noncontiguous groups gather ordered
indices. Pure projections can share columns through `df.select` when the checked body
constructs a closed row from direct field paths.

Query nodes retain checked row types, layouts, and spans. Materialization follows
dependency order. Projection and predicate fusion requires proofs for slots, work, and
depth, and uses eager kernels when unsupported. CSV, Arrow, and Parquet validate the input
before building columns or falling back to rows without reopening. Arrow and Parquet
publish completed output from staging, and IPC folds admit one wire frame at a time.
[Query semantics](specification.md#deferred-queries-and-table-analytics) ·
[Interchange](specification.md#arrow-ipc-and-parquet) ·
[Interchange oracle](../tests/oracles/tabula_ii_oracle.py)

## Interactive inspection

The REPL caches lexing and layout by exact source text. It resolves dependencies again and
rechecks each declaration candidate before accepting it. The cache holds fragment-relative
tokens and clears on reset. Previews use logical cells and columns, and `:time` separates
evaluation from rendering. [REPL commands](specification.md#native-environment) ·
[Transcript tests](../tests/tooling/repl.rs)

## Performance

Use locked release builds with matching compiler, host, workloads, policy, and limits.
The common runner checks output and work, isolates Flux settings, and records binary
identities and timings after warmup.

```sh
cargo build --locked --release
python3 -B benchmarks/run.py target/release/flux
python3 -B benchmarks/run.py --baseline BEFORE --candidate target/release/flux
```

Use a compatible locked release for `BEFORE`. CLI latency includes startup, preparation,
execution, output, and shutdown. Use the measurement guide for phase timings and
in-process execution. VM cutover has its own qualification protocol.
[Benchmarks](../benchmarks/README.md) · [Cutover protocol](../benchmarks/qualification/TRANSITUS.md)
