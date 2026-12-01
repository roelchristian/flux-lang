# Exactitudo: exact arithmetic and mixed-scale ordering

The workload generator checks signed wide-integer summation, rational
summation with recurring denominator factors, and stable decimal-key sorting
in both directions. The order controls include same-scale keys, close scales
at 1,024–1,028, and gaps between 0, 2 and 1,024. Each key has an original
ordinal; equal mathematical keys at different written scales must retain the
order of their tags. The oracle uses Python integers and `Fraction`, not
the Flux comparator. The workload reports SHA-256 of the authored input,
logical work, and tracked allocation counters under both execution policies.

```sh
python3 -B benchmarks/exactitudo.py target/release/flux --rows 32 256 768
python3 -B benchmarks/exactitudo.py ./candidate-flux --baseline ./baseline-flux --rows 128 --runs 3
```

The optional reference run uses the same source, host, and controlled Flux
settings for both binaries and rejects mismatched logical work. Timed runs
warm both binaries, alternate their order and report every sample. CI runs
a small untimed oracle check; it imposes no timing threshold.

## One measured change

For admitted decimals `a × 10^-s` and `b × 10^-t`, both denominators are
positive. When signs agree, compare signed coefficients at the greater scale,
scaling only the coefficient with the smaller scale by `10^|s-t|`. Same-scale
values and differing signs already order directly. This avoids reducing two
fractions and keeps the value, its stored scale, admitted sort buffers,
logical metering and cancellation polling unchanged. The aligned coefficient
is a temporary comparison value, not a stored decimal under the result bit
cap. The tracked budget does not measure all BigInt comparator scratch.

Before and after builds both passed all 15 workload/size combinations
(32, 256 and 768 rows), including both optimized and generic policies,
with identical source digests and logical work. Example median wall time
at 128 rows on one Linux host (Rust 1.85 debug builds, three samples,
startup/checking/execution/output included):

| Workload | Baseline ms | Candidate ms | Logical work (both) |
|---|---:|---:|---:|
| Wide integer sum | 7.223 | 7.635 | 139 |
| Rational sum | 23.640 | 24.550 | 903 |
| Decimal, same scale | 26.942 | 28.334 | 39,829 |
| Decimal, close mixed scales | 2,682.135 | 33.407 | 39,833 |
| Decimal, wide scale gap | 196.607 | 33.007 | 58,293 |

These measurements identify a particular high-scale comparison overhead.
The short controls varied by a few milliseconds and do not establish a
general speed change. This is not a comparison with other numerical
ecosystems or a claim about peak process memory. Exact rationals can still
grow substantially; this comparator change does not address their arithmetic.
