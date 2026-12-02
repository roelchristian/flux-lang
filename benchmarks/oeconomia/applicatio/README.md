# Oeconomia: aligned reconciliation

This supplementary control compares explicit sequence pairing and tuple
selection with counted aligned application. Both programs derive signed
variances and rate-weighted residuals from three exact integer sequences.
The independently calculated results are `[20 -10 10]` and `[40 -30 40]`,
with a weighted total of `50`. The original Oeconomia corpus is unchanged.

From the repository root:

```sh
cargo test --locked --test examples oeconomia::applicatio -- --nocapture
```

The test admits both forms as checked HIR and compares the output in both
execution policies. It reports authored tokens, token characters, nesting
and bindings, as well as per-form compiler and tracked execution metrics.
These are measurements of this equal-length case, not a claim of identical
resource charges or failure order for arbitrary programs.

| Form | Tokens | Token characters | Nesting depth | Bindings | Logical work | Peak tracked bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Explicit pairing | 81 | 221 | 2 | 6 | 199 | 3,884 |
| Counted aligned map | 67 | 199 | 1 | 6 | 115 | 2,616 |

Rust 1.85.0 on Linux, with the same numbers in both execution policies.
