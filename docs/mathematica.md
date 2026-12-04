# Mathematica II: mathematical library maintenance

M.01 audits the checked mathematical surface at main
`ed3623c6cffce3de114ed85dff569a38f8615cf1`. It changes no native operation,
grammar or backend policy. The [specification](specification.md#standard-library-and-host)
defines the public contracts; the executable census avoids a second registry.

## Census

```sh
cargo test --locked --test tooling mathematica_census -- --nocapture
cargo test --locked --test tooling mathematica_compatibility -- --nocapture
```

The first command emits deterministic tab-separated rows for the `math`,
`poly`, `num`, `lin`, `cx`, `stat`, `dist`, `rng`, `reg`, `infer`, and `arr`
namespaces, plus compatibility namespaces `stats` and `statistics`. The
rows are generated from [namespace exports](../src/core/registry/exports.rs)
and the [registry](../src/core/registry/mod.rs), not a handwritten list of
operations. Each records the qualified spelling, export or registry-only
visibility, runtime or recognized-only availability, canonical name, HIR
identity, arity, rule, shape, effect and signatures rendered by native help.
An empty signature field means help does not enumerate concrete signatures
for that entry; it does not imply any callable domain is unchecked. A
namespace row records the namespace inventory, not proof that the name can
be used in every expression, reification, or optimizer context. Filter
`visibility=namespace` and `availability=Runtime` for callable exports;
group by identity to distinguish spellings from operations.

At the audited revision the census yields 226 qualified spellings: 223
runtime exports across 215 checked identities, two recognized-only exports,
and one registry-only lowering target (`arr.sum_axis`). These are
revision-specific counts, not a permanent size constraint.

The compatibility assertions separate aliases from differently implemented
successors. For example, `stats.mean`, `statistics.mean` and `stat.avg` all
select `avg`. `stat.mean` is a different operation. `stats.cor` and
`statistics.cor` are recognized but not executable; `stat.cor` is the
checked Pearson operation. See the existing
[statistical compatibility witness](../tests/data/statistics.rs) for the
different answers from old and new standard deviation on the same binary64
sample. Do not bulk-rewrite the compatibility namespaces or count their
spellings as new mathematical kernels.

## Confirmed overlaps

These are source findings at the baseline, not claims that the listed
public operations are interchangeable.

| Overlap | Verified source and safe next step |
| --- | --- |
| Matrix diagonal extraction | [`linear::common`](../src/stdlib/math/linear/mod.rs) copies the matrix diagonal in the rank-two `LinDiag` branch. [`array::algebra::diag`](../src/runtime/array/algebra.rs) returns a strided view. Share checked diagonal geometry where useful, but retain `lin.diag`'s vector-to-matrix case, `linerr`, allocation accounting and failure order. |
| Ordered matrix products | [`approximate::matrix_multiply`](../src/stdlib/math/linear/approximate/mod.rs) multiplies and adds in index order for real `lin.pow`. [`algebra::matmul`](../src/runtime/array/algebra.rs) uses a packed kernel or `contracted`. The per-output arithmetic overlaps; `lin.pow`'s exponent schedule and typed nonfinite error do not. Generic `arr.dot`, `arr.mul` and [`arr.contract`](../src/runtime/array/tensor/contract.rs) already share `contracted` where they have ordinary product-sum cells. Empty-axis tensor products deliberately do not add a zero to each product. |
| Positive-argument beta function | [`math::special::beta`](../src/stdlib/math/special.rs) and [`probability::special::ln_beta`](../src/stdlib/math/probability/special.rs) independently implement related log-beta reductions; the large-argument Stirling correction polynomial is duplicated. Factor stable common parts under the special-function oracles. Preserve the reciprocal fast paths of `math.beta`, the logarithmic and tail algorithms used by probabilities, and each caller's range/error contract. |
| Legacy and checked statistics | [`collections::{variance, percentile}`](../src/stdlib/collections.rs) and [`statistical`](../src/stdlib/math/statistical/) overlap mathematically. They differ in representation, rounding or admission, so neither an alias rewrite nor merging error precedence is justified. Keep compatibility behavior explicitly tested. |
| Already shared, not refactor targets | `lin.norm` and `lin.frob` share scaled accumulation in [real linear algebra](../src/stdlib/math/linear/approximate/mod.rs). [Regression](../src/stdlib/math/regression/fit.rs) uses the [Algebra QR engine](../src/stdlib/math/linear/approximate/qr.rs). [Statistica's dense adapter](../src/stdlib/math/statistica.rs) uses the same descriptive kernel as sequences but copies rank-one samples; the copy is a representation cost, not duplicate estimators. |

## What belongs in Flux

| Prefer | Boundary |
| --- | --- |
| Authored Flux for a mathematical composition | Use verified axis forms, dense literals, tacit functions, captures, explicit exact-to-real conversions and existing checked operations. Good first candidates are combinations of transforms, model postprocessing, finite-difference assembly, and derived contractions expressible with the required semantics. Prefer one short executable example over adding a native convenience operation. |
| Native implementation for a numerical primitive | Keep packed layout traversal, exact integers/rationals, stable reductions and special-function tails, kernels with sensitive rounding, factorizations/iterative solvers, and deterministic RNG state transitions behind checked contracts. Do not translate these into plausible-looking formulas that lose stability, alter ordering or allocate a different algorithm. |
| Separate compatibility wrappers from implementation kernels | Author dispatch wrappers or policy in Flux only when the public signature, shape, exactness, errors and resources can still be preserved. An existing native name does not acquire source-module behavior merely because a sample can express a similar computation. |

[Checked composition](../examples/mathematics/checked-composition.flx) is a
qualified Flux example. Its exact rational Horner fold agrees with
`poly.eval` on that fixture, and its attached-axis sum agrees with the
explicit seeded fold on the same array. These are witnessed identities
on a particular domain, not production substitutions. A native polynomial
operation may normalize coefficients or admit work differently, and a
real or partial fold may fail or round differently. Keep expanded references
in a test when they expose the proof, and keep the clearer form in examples.
Do not require tacit form for loops or typed recoveries where named state
makes the semantics easier to audit. No new symbolic form is needed.

## Reproducing a comparison

1. Pin candidate and baseline SHAs, Rust/build profile and features, machine
   and OS, the fixture hash and size, and all `FLUX_*` overrides. Clear
   inherited overrides not part of the experiment. Keep the HIR/VM route
   and optimizer settings explicit; a shared native call is not evidence
   that the VM owns the whole workload.
2. Establish parity first: check types/shapes, ordinary and explicit
   `run-hir` output and exit status with `FLUX_OPTIMIZE=0` and `1`.
   Include authored error spans, competing failures, empty/strided input,
   exact rounding, signed zeros and cost cutoffs as applicable. Apply
   scaled-error or residual criteria, not decimal-string equality, to an
   explicitly approximate algorithm evaluated against an independent
   oracle. Start with the existing [exact](../benchmarks/exact_numeric_oracle.py),
   [algebra](../benchmarks/algebra_oracle.py),
   [special-function](../benchmarks/mathesis_oracle.py) and
   [statistics](../benchmarks/statistica_oracle.py) oracles.
3. Count authored lexer tokens, bytes and lines, including declarations
   and imports needed to reproduce the comparison, before drawing density
   conclusions. The source counter below measures the actual
   canonical fixture, not tokens synthesized by formatter/layout or code
   in an external preprocessor.
4. Measure matched work with `flux profile FILE` (logical work, tracked
   peak/cumulative memory), and `flux phases FILE` (compilation and
   evaluation separately). `FLUX_MACHINA_METRICS=1` adds numerical counters;
   `FLUX_EXECUTION_METRICS=1` adds HIR execution counters. Tracked memory is
   not process RSS; logical work is not time. For timings use paired
   release binaries, warm up once, alternate order for repeated runs,
   publish samples and medians and report noise or differences in
   resource admission. The existing [benchmark helpers](../benchmarks/common.py)
   provide a clean environment and paired samples. Do not promote an
   optimization claim from the tiny qualification example. It currently
   contains 109 authored tokens, 437 UTF-8 bytes and 17 lines.

```sh
cargo test --locked --test tooling mathematica_source_footprint -- --nocapture
cargo build --locked --release
FLUX_OPTIMIZE=0 target/release/flux profile examples/mathematics/checked-composition.flx
FLUX_OPTIMIZE=1 FLUX_MACHINA_METRICS=1 FLUX_EXECUTION_METRICS=1 \
    target/release/flux phases examples/mathematics/checked-composition.flx
```
