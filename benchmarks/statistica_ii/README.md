# Statistica II: direct dense reads

`dense-covariance.flx` computes population covariance with the same immutable
4,000-cell dense array as both operands. It returns `?1 5333333/4`, since the
variance of the equally spaced integers 1 through 4,000 is
`(4000^2 - 1) / 12`.

Profile independently built binaries with both execution policies; for example:

```sh
FLUX_OPTIMIZE=1 path/to/flux profile benchmarks/statistica_ii/dense-covariance.flx
FLUX_OPTIMIZE=0 path/to/flux profile benchmarks/statistica_ii/dense-covariance.flx
```

Compare stdout, `work_units`, `tracked_peak_bytes`,
`tracked_cumulative_bytes` and `reservation_acquires`. These metrics report
instrumented reservations, not process RSS or measured throughput. The script
deliberately keeps dense input construction in both runs and uses a result
with no length-proportional output. The statistical operation retains its
original per-operand logical work and process cancellation checkpoints even
though it no longer builds a boxed sequence copy of either operand.

See `tests/data/statistics.rs` (`dense_layouts`) for packed/generic parity on contiguous,
offset and strided views, exact decimal tie representations, validation
precedence, and a tight-memory execution of this fixture.
