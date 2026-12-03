# Ferrum I / 0.93.03: Compilation and prepared execution

`phase_probe.rs` is a private, standalone measurement driver linked to a
prebuilt Flux library. It is not a Cargo binary target, a new execution API,
or a backend selector. It uses existing module loading, independently admitted
`Prepared` graphs, and the ordinary and resource-profiled embedding entries.
No compiler or runtime build flags are changed by this measurement.

## Build and run

From the repository root, reuse the library from your comparison build. This
does not rebuild Flux when the matching library and Rust dependency artifacts
already exist:

```sh
cargo +1.85.0 build --locked --release --lib
python3 -B benchmarks/ferrum/phase_runner.py build \
  --rustc "$(rustup +1.85.0 which rustc)" \
  --library target/release/libflux_lang.rlib --library-profile release \
  --revision "$(git rev-parse HEAD)" --output /tmp/ferrum-phase-probe \
  --receipt /tmp/ferrum-phase-build.json
python3 -B benchmarks/ferrum/phase_runner.py run /tmp/ferrum-phase-probe \
  --build-receipt /tmp/ferrum-phase-build.json --rounds 22 --warmups 2 \
  --case 'matrix-contraction/*' --case 'module-loading/*' \
  --output /tmp/ferrum-phase-report.json
FERRUM_PHASE_TEST_PROBE=/tmp/ferrum-phase-probe \
  python3 -B benchmarks/ferrum/test_phases.py
```

For a hashed library in Cargo's `deps/`, the linker uses that same dependency
directory automatically. Use `--dependencies` when reusing artifacts in a
different layout. The driver requires the same pinned Rust 1.85.0 compiler to
link. `--library-profile debug` is suitable for verifying behaviour only.
Build metadata records the exact library, driver source and executable
hashes. The submitted library revision and build profile are attestations,
not facts that Rust can recover from an arbitrary prebuilt rlib.

The wrapper uses the checked-in Mensura fixture corpus and expected outputs.
The low-level probe takes paths for test purposes. Give it only trusted
source: it calls trusted-host embedding paths to match the ordinary and
profiled policies. Its injected file-open service denies file reads and its
stdin/stdout are in memory, but that does not sandbox all other host
operations.

## Timing boundaries

| Report path | Timed region | Not timed |
| --- | --- | --- |
| `compile.samples` | Uncached module load, lexical analysis and parsing; resolution, inference, HIR lowering and independent admission | Evaluation, execution teardown, reporting, subprocess startup |
| `prepared.samples[].a_ns` | Ordinary execution against one already admitted HIR graph, including fresh evaluator state, initializers, effects and rendering to memory | Source loading or admission, host-buffer setup, transcript checking, subprocess startup |
| `prepared.samples[].b_ns` | Same workload/host/options with the existing resource observer enabled | The same exclusions as the plain arm |
| `run.py` (0.93.01) | End-to-end Flux CLI wall time | Profiling and semantic checking in the paired wall-time series |

A cold compile means a new frontend graph on each repeat, **not** a flushed
operating-system page cache. Compile wall time additionally includes clerical
compiler work not assigned to the individual phase readings; use the measured
total instead of summing phases. Elaboration is the existing HIR lowering
and admission phase. If a backend creates an executable image lazily inside
its runtime entry, the cost belongs to prepared execution in this report.
The probe does not assume HIR admission prebuilds a bytecode image.

For each prepared case and optimizer policy, the driver loads and admits
exactly once. Each timed call has a fresh evaluator, default runtime budgets,
an independent input cursor and captured-output buffer and identical host
services, stdin, arguments and declared status. Values and action results
are not cached. Every call (including warmups and profiled runs) must match
the independent exact stdout and exit status **after** its clock stops.
An independent self-test reuses one admitted graph with 16 distinct stdin
markers for 32 executions. It requires real input, exact EOF behaviour, a
changing transcript, and exit status 23 from both paths. Neither a stale
cursor nor a previous result could pass.

The profiled arm is an **observer-effect experiment**, not normal throughput.
Plain and profiled runs alternate order within a single process, with raw
nanoseconds and resource observations retained in JSON. The paired
median/interval reuse the Mensura method. Negative estimates on small or
shared-host cases are not evidence that resource profiling speeds up Flux.
Use `--cpu` for explicit Linux affinity when needed and record host noise.
This runner never certifies throughput.

You can choose `--regime compile` or `--regime prepared` for a single
regime, and `--policy 0` or `--policy 1` for a single prepared optimizer policy.
The `matrix-contraction` and `dense-pointwise` cases are kernel-directed
prepared workloads: they still include admitted operation dispatch and
operand setup, and they do not measure a single native symbol in isolation.
Likewise, running whole-process `perf stat` around this driver is not an
isolated PMU measurement. A verified event enable/disable boundary and
true native-kernel-only harness remain separate from these elapsed readings.
