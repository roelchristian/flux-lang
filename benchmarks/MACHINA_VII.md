# Machina VII execution baseline

This baseline measures the checked HIR evaluator before executable lowering.
It adds no Flux syntax and changes no invocation or execution policy.

```sh
cargo build --release --locked
python3 benchmarks/machina_vii.py target/release/flux --runs 7 > mensura.json
```

The suite uses reproducible 8,000-element workloads: counted tail recursion,
nested monomorphic scalar calls, an escaping numeric closure used as a
callback, polymorphic callback forwarding, aligned binary callbacks, a packed
real-array expression, and a comparison that can fuse. The first six
fixtures check an independently calculated integer result (represented as
a real for the packed fixture); the fused comparison checks the output shape
and independently predicted values at both ends and the midpoint. The
harness checks the result via `run-hir` in both execution policies before
timing. There are no measured `print` calls, so no output rendering or
transfer to attribute to execution. The same workloads should be retained
for backend differential testing; they are not a general-purpose benchmark.

`flux phases` reports parsing/module loading, resolution, inference, elaboration
(including independent typed HIR admission), and evaluation separately. The
evaluation interval includes runtime option setup and exit-status
interpretation, not process startup, frontend work, or rendering. There is no
executable-lowering timing yet because this backend has none. Each arm is
warmed once, then order alternates between ordinary phases and phases with
execution counters. The harness saves all evaluation samples plus frontend
medians, policy, binary digest, and platform. One further observed run adds
the existing numerical counters to confirm that the packed workload reaches
the relevant native path and to record logical work.

## Counter boundaries

`FLUX_EXECUTION_METRICS=1 flux phases FILE` reports descriptive event counts;
it coexists with `FLUX_MACHINA_METRICS=1` in a single run. The default does
not collect these counters. These are not timer-based attributions, resource
charges, process allocation counts, or attempts to count every Rust clone.

| Counter | Boundary |
|---|---|
| `hir_dispatches` | Enter the evaluator's expression-dispatch match, after ordinary admission and charging. Specialized native work is not counted as synthetic HIR dispatch. |
| `lexical_lookups` | Start a ready lexical-value search, including read-only lookups made by the numerical planner. |
| `lexical_frame_probes` | Probe one existing frame's binding map during that search. |
| `lexical_value_clones` | Clone a found value on an evaluator load. This may only increment an owner reference count. |
| `type_queries` | Request a materialized type at a lexical environment, including closed types. |
| `type_evidence_hits` | Resolve a type variable, structural row, or constructor from lexical instance evidence during substitution. |
| `instance_frames` | Install user call-site type evidence into its activation. |
| `call_preparations` | Enter the shared application protocol after the work charge. |
| `direct_value_buffers` | Build a nonempty argument value vector at a direct HIR call. |
| `checked_unary_value_buffers` | Build a one-value vector at the common checked unary helper for primitive dispatch. Other primitive or retained-prefix allocations are not counted here. |
| `partial_backings` | Allocate persistent argument backing for a newly returned partial application. |
| `shared_callable_copies` | Copy a shared callable instance at the application boundary instead of unwrapping a unique owner; a Signatura user instance only clones the shared descriptor handle. |
| `user_closure_builds` | Build a user callable for a named definition or anonymous closure. |
| `inline_user_value_bundles` | Saturated user calls consuming nonempty inline argument storage. |
| `inline_user_type_bundles` | Saturated user calls consuming nonempty inline checked input types. |
| `elided_scalar_prefixes` | An admitted scalar dyadic call replaced an inert first partial with its application checkpoint. |

Counts identify where to look, not which operation dominates wall time.
Changes to instrumentation itself, allocation behavior or workload size can
shift timings; compare like-for-like locked builds on the same machine with
counters off for throughput. The measured observer effect compares on versus
off within the same instrumented binary, not against a binary lacking the
observer check. The binding probes, type matching and callback preparation
sites are reusable measurement boundaries for later representation work.

## Initial reference sample

Locked Rust 1.85.0 x86-64 Linux release build on an Intel Xeon Platinum
8573C host, based on HIR revision `735f220`. Seven alternating pairs per
workload and policy after warmup. The host was shared and busy (one-minute
load average about 17); the timing sample records variability and is
illustrative, not a throughput claim or pass/fail gate. Release binary
SHA-256: `6b475534f66a6882ae6a94cf8ab4c6d7b99d024d000edde274c62eb54935d6b2`.

| Workload | Generic eval ms, counters off | Optimized eval ms, counters off | Optimized eval ms, counters on |
|---|---:|---:|---:|
| Tail recursion | 72.212 | 60.097 | 64.765 |
| Direct scalar | 120.531 | 149.560 | 128.521 |
| Captured callback | 69.661 | 41.326 | 47.407 |
| Polymorphic callback | 28.688 | 30.954 | 57.486 |
| Aligned callback | 41.731 | 33.499 | 38.968 |
| Packed expression | 14.594 | 0.468 | 1.351 |
| Fused comparison | 10.760 | 0.327 | 0.265 |

The times sometimes reverse between ordinary and observed runs or between
execution policies even when event counts agree. These differences are not
evidence that telemetry makes execution faster or that any policy regresses.
For before/after work, rerun on a quiet machine and compare the per-sample
distribution, not just these medians.

| Workload, optimized | HIR dispatches | Binding-map probes | Applied type evidence | Call preparations | Direct value buffers | Checked unary value buffers |
|---|---:|---:|---:|---:|---:|---:|
| Tail recursion | 88,013 | 40,004 | 0 | 8,001 | 32,003 | 0 |
| Direct scalar | 152,013 | 88,004 | 0 | 16,001 | 64,003 | 0 |
| Captured callback | 40,014 | 32,003 | 0 | 8,001 | 16,005 | 0 |
| Polymorphic callback | 8,014 | 8,006 | 8,006 | 8,001 | 5 | 0 |
| Aligned callback | 15 | 0 | 0 | 16,000 | 5 | 16,000 |
| Packed expression | 21 | 11 | 0 | 0 | 7 | 0 |
| Fused comparison | 33 | 12 | 0 | 0 | 12 | 0 |

The direct scalar loop makes 72,003 lexical value clones and probes its
binding maps 88,004 times. This identifies repeated lexical lookup and
argument preparation as concrete targets for slots and a contiguous ABI.
The polymorphic callback installs 8,001 instance frames, compared with
none in the monomorphic captured callback. The aligned callback creates
8,000 intermediate partial backings for 8,000 rows, despite its 15 HIR
dispatches. That makes a saturated native-to-Flux callback boundary worth
measuring independently of the VM instruction loop. The optimized fused
comparison admitted one region covering 8,000 cells, while the generic
comparison admitted none; the packed expression does not require
fusion to provide a packed-kernel control.
