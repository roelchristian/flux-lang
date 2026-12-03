# Contractio V: ordered matrix powers

`lin.pow` and the generic path of `arr.mul` (`*/:`) now share one private
row-major matrix product traversal. Each cell starts with its domain's
additive identity and visits the shared axis in ascending order, checking
each multiplication before the corresponding addition. The packed
`arr.mul` kernels retain their separately admitted specialization; this
change does not let a linear-algebra power bypass its own error or budget
rules.

The low-bit square-and-multiply order is unchanged. An accumulator starts
as the first selected base, not as an identity product, so a first power
keeps its decimal scale and any signed real zeros. The exact path still
charges the initial (n^2) work, one unit per bit, and (n) per output cell
in each product. The real path still admits the exponent's bit length and
precharges (n^2 + (b - 1 + p - 1)n^3) for a positive exponent with (b)
bits and (p) set bits; its zero exponent only charges (n^2). Public
shape failures, checked real nonfinite failures, and fatal exact-size
and work failures remain distinct.

Only the live base and accumulator retain values between products. A
third reserved buffer can be recycled; clearing it drops superseded
exact values promptly. The final buffer carries its existing reservation
into the exact dense result. Exact power still admits reachable scratch
before charging its initial work: one buffer for an exponent of zero or
one, two for a higher power of two, otherwise three. If both layouts do
not fit, memory still takes precedence over insufficient work at that
boundary. When the smaller layout now fits, the first reported error
can instead be a later work or arithmetic failure. This is a physical
admission improvement, not a changed logical charge. Unoptimized real
execution still converts its result to generic dense storage.

`ordered-power.flx` compares native power with independently written
symbolic contractions across natural, integer, rational, decimal, and
binary64 arrays. It includes an exact decimal transpose and a summation
whose result changes when the inner order changes. The test target also
covers empty squares, exact widening and distinct typed/fatal failures.

`power-profile.flx` runs two 16×16 powers with exponent 45. Use matching
debug or release builds before and after the change:

```sh
FLUX_REGISTRUM=0 FLUX_OPTIMIZE=1 /path/to/baseline/flux profile benchmarks/contractio_v/power-profile.flx
FLUX_REGISTRUM=0 FLUX_OPTIMIZE=1 /path/to/candidate/flux profile benchmarks/contractio_v/power-profile.flx
```

Compare identical stdout and `work_units` before comparing
`tracked_peak_bytes`, `tracked_cumulative_bytes`, and backing reservation
counts. These are instrumented resource metrics, not RSS or elapsed-time
performance measurements. Repeat with `FLUX_OPTIMIZE=0` to cover the
generic storage policy.
