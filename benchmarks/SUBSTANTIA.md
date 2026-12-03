# Substantia: inline exact value storage

An inline exact atom keeps its signed numerator and positive denominator as
two 64-bit limbs each. Their full 128-bit values are reconstructed by value;
the native checked arithmetic, widening/demotion points, domain tag, and
logical work and exact-bit guards are unchanged. This removes the need for
16-byte alignment in generic value buffers without boxing any previously
inline atom. This is private Rust storage, not a byte representation for
interchange. Scale-preserving decimals still use their existing storage,
and real/complex payloads including signed zero are unchanged.

## Reproduce the comparisons

Build the Structura parent and the candidate with the same locked toolchain,
using different `CARGO_TARGET_DIR` locations for the two revisions, then
compare the two native executables:

```sh
cargo +1.85.0 build --locked --release --bin flux
python3 -B benchmarks/substantia.py /path/to/control /path/to/candidate --items 4096 --runs 21
python3 -B benchmarks/exact_numeric_oracle.py /path/to/candidate
```

The comparison verifies results independently and checks profile ledgers
and logical work in both policies before comparing execution-time samples.
Preparation and execution are timed separately with observers off; work and
physical reservation totals come from separate profiled runs. None of the
measured scripts writes output. Shared-host timing is noisy, not a
throughput promise. The ledger excludes allocator overhead and process RSS.

## Debug-profile control

These rows were first reproduced on Linux x86-64 with Rust 1.85.0 in the
debug profile: Structura production code `50de27e` (unchanged in its
documentation update `1668f5b`) and the Substantia change `6c6cbe0` on
that parent. The optimized and reference policies gave the same work
figures within each workload, and each binary returned the checked result.

| Workload | Logical work, unchanged | Tracked peak bytes, before → after |
| --- | ---: | ---: |
| Sequence, 4,096 integers | 4,108 | 196,712 → 163,944 |
| Sequence, 4,096 small rationals | 32,786 | 394,008 → 328,344 |
| Sequence, 4,096 full-width rationals | 45,074 | 394,008 → 328,344 |
| Sequence, 256 wide decimals | 1,552 | 58,136 → 53,912 |
| Packed integer control, optimized | 12,317 | 65,940 → 65,876 |
| Dense integer control, reference | 12,317 | 393,660 → 328,052 |

The four-limb exact atom and `V` now fit 40 bytes, down from the 48-byte
generic slot in the control. The integer sequence's 32,768-byte peak saving
is exactly 4,096 slots × 8 B. At a physical memory cap of 165,000 bytes, the
candidate verifies this workload while the control reports a tracked
memory limit in both policies. The packed integer array still uses its
specialized backing when optimized, rather than attaining a large
additional payload reduction from changes to generic values.

The independent numerical oracle passed all 1,020 specimens on the debug
candidate. Separate CLI comparisons across run modes, work cutoffs and
exact-bit limits retained authored output, exit codes and diagnostics
in all 48 pairs (physical-memory differences were tested separately).

## Exact release-profile comparison

On Linux x86-64 with Rust 1.85.0, the `7965c84` Structura parent and a
fresh build of `251c00c` reproduced all tracked-byte and logical-work rows
above, including the 165,000-byte threshold in both execution policies.
The release candidate also passed all 1,020 independent numerical specimens
and matched the parent in all 48 work/exact-bit cutoff comparisons. The
two executable SHA-256 digests were distinct (`e2dc82f9…`, `d1b0d322…`).

Medians below are execution only, from 21 paired and alternating samples.
They are illustrative: spreads overlap even for the fastest-looking
rational workload, and the other medians move in both directions. They do
not establish a speedup or a regression in interpreter throughput.

| Workload | Reference, ms (before → after) | Optimized, ms (before → after) |
| --- | ---: | ---: |
| Sequence integers | 0.765 → 0.758 | 0.575 → 0.679 |
| Small rationals | 7.272 → 4.716 | 7.246 → 4.590 |
| Full-width rationals | 9.281 → 9.158 | 9.472 → 9.057 |
| Wide decimals | 0.925 → 1.051 | 0.426 → 0.402 |
| Packed integer control | 1.096 → 1.056 | 0.169 → 0.173 |
