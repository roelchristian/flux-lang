# Probatio VI — Second streamlining tranche

This pass targets repeated compilation and execution, using the merged first
tranche, `05535caacf578d685aa9f0641d9359898d984cb2`, as its baseline.

| Ordinary suite measure | First-tranche baseline | Second tranche |
| --- | ---: | ---: |
| Traced Flux subprocess launches | 10,105 | **6,185 (38.8% fewer)** |
| Warm execution median | 64.254 s | **35.474 s (44.8% lower)** |
| Warm samples | 62.422, 66.086 s | 35.308, 35.641 s |
| Sampled summed process-tree RSS, median | 165,758 KiB | 152,544 KiB |
| Largest individual-process RSS, median | 71,140 KiB | 71,168 KiB |
| Integration Rust files | 206 | 199 |
| Dedicated Rust test source | 2,323,507 bytes | 2,336,208 bytes |

These are two exploratory samples per variant on the same Linux Cloud machine,
using Rust 1.85.0 debug binaries. No other task build or test ran concurrently
with the untraced samples. Memory figures are sampled summed RSS, not physical
memory/PSS or a true peak; shared pages can be counted more than once. The
individual-process figure is essentially unchanged. Neither time nor memory is
controlled release-performance evidence.

The subprocess count is about **49.2% below the original `b174e44` inventory's
12,187 launches**. The initial source/file goals are not yet met: this tranche
adds 12,701 Rust bytes (0.55%) for explicit policy conversion, stronger
qualification and diagnostic assertions. It does not hide test source in other
formats or treat renamed files as deleted coverage. The baseline already
includes PR #350's benchmark reorganisation, so its source counts differ from
the earlier pre-integration first-tranche measurements.

Commands, output hashes, per-target durations, sample limitations and the
dispatcher source are retained in [second-measurements.json](second-measurements.json).
The dispatcher runs the seven precompiled Cargo test targets sequentially,
leaving libtest parallelism unchanged. Both variants use the same workspace cwd.
Baseline executables were preserved before editing; their compiled fixture/CLI
paths still refer to the original workspace. Production sources and external
fixtures were unchanged. Both baseline runs passed all 2,441 ordinary tests.
Raw receipts are temporary session artifacts; the compact record is persistent.

## What changed

- [Runtime contracts](second-runtime.md): compile each source once, independently
  validate HIR once, and compare optimized/generic executions with explicit
  resource options. Preserve full structured errors, rendered diagnostics,
  status and completed effects. Named CLI cases qualify every resource ceiling
  and both execution entry points. The entry points share the same evaluator
  after validation; repeating that ingress for every fixture adds no distinct
  semantic observation.
- [Language families](second-language.md): ten historical callable/composition
  files become four semantic owners, with redundant alias traversals removed.
- [Arrays and source fixtures](second-arrays.md): one array owner retains all
  37 tests; ordinary positive, static-error and runtime-error cases use shared
  in-process helpers. Materialized/import/export and interface cases keep their
  required path/CLI admission.
- [Compiler and metadata](second-compiler.md): 433 pure builtin compilations
  become 19 named-family compilations. Every witness survives, with isolated
  reruns for failure attribution. Structured catalogue checks replace repeated
  help-text probes. Type admission has a fast noncumulative-budget law.
- [Interfaces and metrics](second-interfaces.md): fourteen runtime cases move
  out of the CLI suite into typed runtime instrumentation. Exact allocation,
  instruction, work/depth cutoff and ownership assertions remain.
- [Context and scale contracts](semantic-contexts.md): shared helpers replace
  local matrices, and duplicate callback-profile executions disappear.

## Fast laws and retained scale qualification

The ordinary suite passes **2,445 tests**, with seven ignored. Six ignored tests
are explicitly executed during extended qualification: the examples matrix,
the original 2,048-definition compiler case and four original 100,000/120,000-step
tail/callback cases. The seventh ignored unit test predates this programme.

Ordinary compiler admission now checks 64 independent 259-node polymorphic
types: each is small, but their total exceeds the 16,384-node per-type limit.
This directly tests the noncumulative law without the quadratic environment
cost of 2,048 shallow declarations. Ordinary frame laws retain the existing
10/1,000 comparisons and add 1,024-step tight-budget cases, including exact
logical-work slopes, bounded frames and memory-growth predicates.

The original scale inputs, outputs, limits and predicate formulas remain
enforced by weekly/high-risk Tier II and all three Tier III candidate platforms.
Each execution first checks the exact ignored test name and archives its log;
an absent test cannot silently pass. Small laws are not a claim that every
large-input defect is equivalent to a small-input defect. Large-scale checks
remain acceptance requirements, including integer-width, checkpoint and
long-lived allocator effects. See [TESTING.md](../../TESTING.md).

## Regression evidence and validation

Three implementation mutations were detected: disabled production work
charging, a discarded element-limit override, and an erroneous cumulative type
quota. Their source was restored and the tree rebuilt. See
[second-mutations.md](second-mutations.md); this is selected sensitivity evidence,
not a suite-wide mutation score.

Local validation passed ordinary targets, all six retained ignored qualification
cases, generic compiler/data/language runs, formatting, Clippy with and without
`backend-audit`, 23 backend-audit tests, the injected-reference bridge, and 63
Python tooling tests. HIR/image forgery, provenance, host authority, cancellation,
VM transition ownership and independent numerical oracles remain protected.
No production implementation change remains in this tranche.
