# Memoria II: runtime representation baseline

Use a pinned Rust 1.85 build and keep compiler, architecture, optimization
policy, and workload size identical between alternatives.

```sh
cargo +1.85.0 build --locked --release
python3 -B benchmarks/memoria_ii.py target/release/flux --items 512 --runs 5
python3 -B benchmarks/memoria_ii.py target/release/flux --items 512 --runs 5 \
    --baseline /absolute/path/to/reference/flux --machina
```

The runner writes JSON Lines. Each workload checks its independently specified
result through the Flux exit code, with no output rendering. `flux profile`
checks and samples the same script in a **separate** execution. Times are
unprofiled medians from `flux phases`: `prep_ns` sums reported parse,
resolution, inference and elaboration times; `eval_ns` includes evaluated
initializers and the action entry but not process startup or the frontend.
The `--baseline` timing arms alternate after warmup. `--reference` disables
numerical optimizations in both arms. Optional `--machina` samples
`FLUX_EXECUTION_METRICS=1` in another execution, when supported by the binary.
A pre-Mensura binary may omit newer profile and Machina fields.

| Workload | Controlled comparison |
|---|---|
| monomorphic / polymorphic | Call the same identity body at the same scalar type via closed vs generic signature. |
| saturated / partial | Same arithmetic and inputs; direct binary call vs bind one argument and apply the residual. |
| nonescaping / escaping | Same scalar capture and unrelated range allocation; invoke locally vs retain the whole sequence of closures before invoking. |
| recursive-scalar / recursive-aggregate | Sum identical values by scalar tail state vs constructing and peeling a sequence. |
| repeated-records | Construct common-layout records, project one field and reduce. |

The escaping and aggregate workloads intentionally differ in scheduling and
storage lifetime from their controls. Compare mechanism counters first;
a ratio of their elapsed times is not an isolated per-call or allocator
benchmark.

## Observability and limits

- `layout_*_bytes` and `layout_*_align` report Rust's inline `size_of` and
  `align_of` on the measured target. For example, the record field includes
  the label handle, not its UTF-8 allocation; function and instance
  measurements can overlap when one is contained in the other.
- `reservation_acquires` counts positive-byte admissions; a growth may
  produce one admission, a shared backing one admission for many users,
  and an allocator call may have no reservation. `reservation_releases`
  counts positive-byte lease drops before the successful completion
  snapshot. It can differ from the number of admissions.
- `reservation_splits` and `reservation_absorbs` count ownership transfers
  of positive bytes without an additional charge. For non-saturated
  measurements `tracked_cumulative_bytes = tracked_live_bytes +
  reservation_released_bytes`.
- `tracked_shared_aliases` counts increments of the backing reference for
  clones and suffix views on already admitted, non-empty `SharedValues`.
  It does not count drops, references to other runtime containers, or
  unadmitted buffers. Grouped backings count once under the first positive
  lease. Profiling and accounting follow their owning runtime ledger;
  unrelated nested evaluations have a separate ledger.
- Logical work, I/O and resource caps are not changed by observing. Tracked
  bytes exclude process RSS, general-purpose allocations, transient
  uninstrumented buffers and native-kernel scratch that has no lease.
  Do not derive process-wide allocation counts or bytes per callback from
  these counters; use an external allocation profiler if that data is
  required. No custom allocator is installed.

## Initial measurements

Rust 1.85.0 locked release, x86_64 Linux, Xeon Platinum 8573C. The
control was Machina Mensura (local sample revision `4691a612`; its code is
the parent of this instrumentation). Optimizations enabled, 512 items,
five unobserved samples after warmup on a shared build host. The table
includes existing ledger and optional Machina observations obtained in
separate runs. Timings are illustrative, not throughput targets.

| Workload | Peak leased bytes | Cumulative leased bytes | Peak frames | Evidence frames | Partial backings | Prep (ms) | Eval (ms) |
|---|---:|---:|---:|---:|---:|---:|---:|
| monomorphic | 50,736 | 349,160 | 4 | 0 | 0 | 0.74 | 0.99 |
| polymorphic | 51,308 | 642,024 | 4 | 512 | 0 | 0.72 | 1.13 |
| saturated | 50,736 | 349,160 | 4 | 0 | 0 | 0.77 | 1.88 |
| partial | 51,128 | 699,368 | 4 | 0 | 512 | 0.91 | 2.73 |
| nonescaping | 54,100 | 2,071,528 | 5 | 0 | 0 | 0.83 | 3.84 |
| escaping | 2,135,184 | 2,458,184 | 1,028 | 0 | 0 | 0.94 | 12.37 |
| recursive-scalar | 1,084 | 150,588 | 3 | 0 | 0 | 1.42 | 6.34 |
| recursive-aggregate | 561,548 | 561,548 | 1,028 | 0 | 0 | 0.78 | 2.56 |
| repeated-records | 155,708 | 329,496 | 3 | 0 | 0 | 0.79 | 2.77 |

Generic identity installs one evidence frame per call at this scale;
monomorphic identity installs none, although both pay 3,088 work units.
The partial path adds 512 persistent prefixes; the escaping case retains
1,028 frames at peak, compared with five for the local-invocation case.
These make evidence reuse, saturation without transient prefixes, and
precise capture the first three Memoria controls for subsequent changes.

### Representation and reservation audit

The instrumented development build on the same target measured the
following Rust layout values (bytes). These are not heap footprints.

| Representation | Size | Alignment |
|---|---:|---:|
| Generic value | 48 | 16 |
| Lexical frame | 104 | 8 |
| Function code | 104 | 8 |
| Callable instance | 168 | 8 |
| Bound argument prefix | 64 | 8 |
| Structural type | 56 | 8 |
| Lexical evidence map group | 216 | 8 |
| Action | 64 | 16 |
| Record field slot | 64 | 16 |
| Shared value handle | 16 | 8 |
| Reservation handle | 16 | 8 |

At 512 items, both binaries agreed on logical work, peak frames, and peak
and cumulative leased bytes in all nine workloads. The new lease events
below came from the development build with profiling on. None of these
workloads splits a lease; the split path is exercised independently in a
ledger test.

| Workload | Admissions | Releases | Absorbs | Tracked backing RC increments |
|---|---:|---:|---:|---:|
| monomorphic | 1,031 | 1,027 | 3 | 0 |
| polymorphic | 2,055 | 2,051 | 3 | 0 |
| saturated | 1,031 | 1,027 | 3 | 0 |
| partial | 2,567 | 2,563 | 3 | 0 |
| nonescaping | 2,055 | 2,051 | 3 | 512 |
| escaping | 2,577 | 2,564 | 12 | 512 |
| recursive-scalar | 517 | 514 | 2 | 0 |
| recursive-aggregate | 1,048 | 1,035 | 12 | 1,526 |
| repeated-records | 1,031 | 1,028 | 2 | 512 |

### Applicatio call storage

`benchmarks/memoria/applicatio.flx` verifies its output via its exit status
and contains 2,000 unary and 2,000 binary scalar callback invocations, an
explicit counted application, and ordinary direct/indirect calls. It performs
no output rendering. For two locked binaries on the same source, use:

```sh
FLUX_OPTIMIZE=0 FLUX_EXECUTION_METRICS=1 FLUX_MACHINA_METRICS=1   ./flux phases benchmarks/memoria/applicatio.flx
```

Example Rust 1.85 Linux development builds, comparing the standalone
Testimonium control with the integrated Applicatio candidate, which also
includes the complex-number changes. This workload does not use context
dependent on those changes. Both optimization policies gave the same counts:

| Event | Before | After |
|---|---:|---:|
| Direct value buffers (includes arithmetic primitive dispatch) | 4,018 | 4,014 |
| Checked unary value buffers | 4,001 | 0 |
| Partial backing allocations | 2,001 | 0 |
| Inline saturated user value bundles | — | 4,004 |
| Inline saturated user input-type bundles | — | 4,004 |
| Elided inert scalar prefixes | — | 2,001 |
| Application checkpoints | 6,005 | 6,005 |
| Logical work units | 26,070 | 26,070 |

The table describes events, not throughput or all allocations. Scalar
result types and actual checked operand types are consulted before elision.
General curried calls, shaped calls and retained partials remain covered by
their existing representation and checks. No timings are claimed.

### Captura retention

`benchmarks/memoria/captura.flx` retains 200 named callables. Each needs
one scalar computed using an unrelated 512-element sequence; only the
scalar is free in the callable body. Run both binaries on the same file:

```sh
FLUX_OPTIMIZE=1 ./flux profile benchmarks/memoria/captura.flx
FLUX_OPTIMIZE=0 ./flux profile benchmarks/memoria/captura.flx
```

Rust 1.85 locked Linux development builds, Locus reference and Captura:

| Metric | Locus | Captura, optimized | Captura, reference |
|---|---:|---:|---:|
| Printed result | 123900 | 123900 | 123900 |
| Logical work units | 107,419 | 107,419 | 107,419 |
| Peak retained frames | 405 | 5 | 405 |
| Peak tracked live bytes | 5,013,952 | 68,384 | 5,013,952 |
| Cumulative tracked bytes | 5,042,662 | 5,026,022 | 5,042,662 |

The optimization therefore changed retention much more than cumulative
tracked bytes in this workload. These are ledger measurements, not native
allocator counts, process memory, timings or a guarantee for every capture.
The CLI regression also uses a 12-frame limit: the optimized run succeeds
and the linked reference reaches the frame limit.
