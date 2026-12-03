# Momenta: one descriptive result, one ordered workspace

`summary.flx` and `separate.flx` print the same nine fields for the same
500-element dense exact sample. The latter uses separate mean, variance,
standard deviation, minimum, maximum, and quartile calculations. This fixture
exercises sharing without replacing the independent mathematical reference.
Run each in both policies:

```sh
FLUX_OPTIMIZE=1 target/release/flux profile benchmarks/momenta/summary.flx
FLUX_OPTIMIZE=1 target/release/flux profile benchmarks/momenta/separate.flx
FLUX_OPTIMIZE=0 target/release/flux profile benchmarks/momenta/summary.flx
FLUX_OPTIMIZE=0 target/release/flux profile benchmarks/momenta/separate.flx
```

Compare logical work, cumulative tracked reservations and output. Peak tracked
memory need not fall proportionally when the expanded program already releases
one ordering before constructing the next. The physical byte counters are
tracked reservations, not process memory or throughput.

`grouped.flx` uses `stat.describe` as an ordinary grouped-record callback.
It demonstrates first-occurrence group order and selected output columns
without introducing a separate grouped-statistics implementation.
