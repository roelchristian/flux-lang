# Mathesis II: checked packed real workloads

Run the same checked Gaussian-envelope cosine with and without optimisation:

```sh
FLUX_OPTIMIZE=0 FLUX_MACHINA_METRICS=1 flux phases benchmarks/mathesis_ii/gaussian.flx
FLUX_OPTIMIZE=1 FLUX_MACHINA_METRICS=1 flux phases benchmarks/mathesis_ii/gaussian.flx
```

The 8,192-cell specimen computes `exp(-x²) cos(2πx)` from one ready
grid and a separately bound scalar `math.tau`. A successful fused
region publishes one packed result; it does not allocate the intermediate
squares, negations, exponentials, phases or cosines. The printed checksum
uses the ordinary, ordered reduction. No reassociation or change to
the floating-point kernels is permitted.

Inspect `plan_fused`, `fused_output_cells`, `work_units`,
`tracked_peak_bytes` and `tracked_alloc_bytes`. The latter two are leased
bytes, not resident memory or the number of allocations. An older optimiser
may report one successful fusion for the arithmetic prefix alone; the Rust
gate separately verifies admission at the full product root. To compare
tracked reservation event counts independently of the numerical planner
counters, run `flux profile` instead of `flux phases` and inspect
`reservation_acquires`. Neither tool measures process allocator calls.

The ready planner requires a supported layout, admitted resources, and
checked callback-free binary64 stages. A domain error or nonfinite trial
result drops speculative output and hands precedence back to the reference
schedule. A committed staged input cannot enter that partial schedule;
controlled runs use the existing cancellable reference kernels.
Exact real-to-integer rounding can use compact packed storage only when
every result and the exact-bit policy admit it. Wide results use the exact
reference calculation. Negative zero, domain checks, checked Result
operations, exact number theory and the backend default are not changed.
