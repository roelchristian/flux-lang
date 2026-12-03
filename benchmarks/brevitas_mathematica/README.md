# Brevitas Mathematica

Run the examples against both execution requests and both optimisation
policies. The gate also reconstructs the seeded Monte Carlo hit count with
SplitMix64, computes the two Bratu peaks from the analytic branch equation,
and verifies the independent four-node stencil eigenpair for the small
Hamiltonian. That example uses only existing gather and contraction
operations; it does not require or qualify the Spectrum eigensolver.
See [Spectrum #305](https://github.com/roelchristian/flux-lang/pull/305)
for the separate dense and matrix-free numerical eigenvalue workload.

```sh
python3 -B benchmarks/brevitas_mathematica/check.py target/debug/flux
```

## Before and after

Authored tokens come from the public canonical lexer, with comments
excluded. Token characters are summed from original source spans. The
baseline examples are from `ed3623c6cffce3de114ed85dff569a38f8615cf1`.

| Unchanged report | Tokens | Token characters |
| --- | ---: | ---: |
| Real least-squares fit | 163 → 153 | 471 → 447 |
| Gram matrix and independent dot check | 115 → 103 | 286 → 240 |
| Ordered generic semiring module | 1,184 → 1,138 | 2,608 → 2,565 |

For example, use the same binary and policy for the old and new sources:

```sh
git show ed3623c6:examples/mathematics/matrix-contraction.flx >/tmp/gram-before.flx
flux profile /tmp/gram-before.flx
flux profile examples/mathematics/matrix-contraction.flx
```

The comparison on the same Mathesis II Linux binary measured 270,761 →
270,750 logical units and 229,616 → 67,312 peak tracked bytes for the Gram
example, from not rebuilding its transpose. The small least-squares case
spent 295 → 288 logical units but its peak tracked bytes rose from 1,919 to
2,111. Removing authored reshapes does not promise lower kernel scratch
space or faster execution. The leased-byte figures are not process memory.

The semiring keeps the complete axis and shape checks, rank errors,
left-to-right witness fold, and the distinction between no contracted axes
(a pure product) and a zero-length contracted axis (the additive identity).
It does not replace the witness fold with a packed numeric reducer or
assume associativity of a supplied callable. The edge example runs against
both the old and new module to anchor this distinction.

To reproduce source counts after building the same checkout:

```sh
rustc --edition=2021 -L dependency=target/debug/deps \
  --extern flux_lang=target/debug/libflux_lang.rlib \
  benchmarks/brevitas_mathematica/tokens.rs -o /tmp/flux-count-tokens
/tmp/flux-count-tokens /tmp/gram-before.flx examples/mathematics/matrix-contraction.flx
```

## Compatibility and callback admission

- Do not redirect or delete the prelude `sd`, `stats.sd` or `statistics.sd`:
  the real sample `[10000000000000000r 10000000000000002r]` gives
  `?1 1.4142135623730951` by the historical algorithm and `?1 1` under
  `stat.sd`. API retirement would need an explicit migration preserving
  the old calculation, not the help-text recommendation alone.
- Argument-aligned `reg.olswith` and the original-order `reg.ols` have
  different first-class signatures. Do not reorder possibly failing
  operands; bind them in their original evaluation order before using the
  configuration-first signature when needed.
- Keep explicit reification in `num.bisect`, `num.newton`,
  `num.integrate` and `num.diff`: their operand positions are not
  registered for lexical callback reification. Their checked pure scalar
  callbacks in `stdlib/math/numerical.rs` still invoke
  `Eval::apply_unary`. An opt-in island elsewhere does not make that
  callback loop VM-owned. The root and integration examples recorded
  44 and 57 HIR fallback dispatches respectively in the tested binary.
- Future VM qualification needs a verified terminal/operand/callback image
  and one-shot solver-state return on the existing scheduler. The
  qualification corpus should compare reversed and zero integration
  bounds, invalid brackets before sampling, separate Newton function and
  derivative order, domain errors versus fatal callback faults, budget
  cutoffs, and cancellation at each reached poll. Reject unsupported or
  unproved callbacks before consuming their operands; no post-admission
  HIR replay. This example PR neither implements that change nor changes
  the default backend.
