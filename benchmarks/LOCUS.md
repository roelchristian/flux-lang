# Locus: admitted lexical slots

Reuse the Memoria II corpus to compare matching Rust 1.85 builds. In one
checkout build the pre-Locus Applicatio control (the executable-IR
inspection patch does not change ordinary execution); in another build
Locus. Provide the resulting paths as `BEFORE` and `AFTER`.

```sh
python3 -B benchmarks/memoria_ii.py "$AFTER" --baseline "$BEFORE" --items 512 --runs 3 --machina
python3 -B benchmarks/memoria_ii.py "$AFTER" --baseline "$BEFORE" --items 512 --runs 3 --machina --reference
```

The harness first checks independently calculated result witnesses through
the ordinary CLI. Its execution counters and resource ledger are sampled
separately from its timing runs. On Linux x86-64, locked development
binaries on Rust 1.85 reported 96 → 80 bytes for one runtime frame; the
generic value remained 48 bytes. Selected optimized workloads:

| Workload | Logical work (both) | Frame probes, before → after | Direct slot reads, after | Reused buffers, after | Cumulative tracked bytes, before → after |
| --- | ---: | ---: | ---: | ---: | ---: |
| Monomorphic | 3,088 | 2,049 → 0 | 1,537 | 0 | 349,128 → 98,720 |
| Saturated | 5,648 | 3,587 → 1,024 | 1,538 | 0 | 349,128 → 123,344 |
| Escaping | 45,587 | 4,101 → 2,048 | 2,051 | 0 | 2,441,800 → 1,958,032 |
| Scalar tail recursion | 7,697 | 3,077 → 0 | 2,564 | 512 | 150,572 → 352 |
| Recursive aggregate | 138,002 | 4,102 → 1,026 | 2,051 | 0 | 545,164 → 311,008 |

All nine workloads kept identical logical work, result witnesses and peak
frame counts in both policies. In the scalar tail case the peak tracked
bytes were 1,068 → 352 and peak frames remained three. The reference
recursive aggregate copies rather than views live suffixes: its cumulative
tracked bytes were 6,800,236 → 6,566,080. Other rows shown above also
matched under the reference policy.

The old frame probe counted searching a symbol-keyed map. The new probe
counts checking a frame on the fallback path; direct slot reads are
separate. Capturing and cross-scope reads still use lexical parents and
therefore do not show zero probes in every workload. These are tracked
resource measurements, not process heap totals or a throughput claim.
