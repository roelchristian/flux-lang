# T.C.01: performance receipt and embedding control runs

C_BASE is `67082c45c14e2d898df8e759f82d23f56c94017a`, tree
`dfd06e75305b7296a889b5daa444383cf1919580`. This is the measurement
prerequisite, not an authorization to change the production default. A
measured failure stays red. A refused VM route is a Programme B ownership
gap, never a timing sample, and hosted correctness CI is not a substitute
for controlled performance evidence.

## Workload manifest and two separate routes

[`manifest.json`](manifest.json) pins the bytes of the three numeric
Initium fixtures, unchanged Machina VII scalar generators, returned-formal
stream, composed query/stream/fold/packed example, short root and two rendering
controls. Every case has an independent intentional exit status and expected
stdout. The rendering pair eagerly constructs the same 1,024-value sequence;
the render-free arm enters a unit action without printing. It is a boundary
control, not a subtraction-based estimate of the rendering phase. The exact
same fixture bytes may be observed through different ingress routes, but those
results are separate.

- For ordinary CLI and phase evidence, use `benchmarks/transitus_perf.py`
  with the exact Flux binary receipt. See its help for report mode,
  workload selection and host controls. The T.C.01 collector provides a
  versioned detail series separate from timing, alternating paired release
  runs, and absolute median, tail and per-child RSS verdicts for supported
  rows. Do not substitute the internal embedding timings for CLI eval or
  process timings.
- For embedding, use the separately built `transitus-c-embedding` probe
  under both explicit backends. It provides supporting evidence about
  repeated safe reuse, raw HIR readmission, graph cloning and frontend
  preparation. It does not count as the CLI performance receipt or
  cross-platform evidence.

## Build and run the embedding probe

Build this example once per exact artifact, in a clean checkout with the
pinned Rust 1.85 toolchain and locked dependencies:

```sh
cargo +1.85.0 build --locked --release --features backend-audit --example transitus-c-embedding
```

Use a distinct `flux-ferrum-build-v1` receipt for
`target/release/examples/transitus-c-embedding`, not the receipt for the
ordinary Flux CLI. As for Ferrum, bind full current Git revision, executable
SHA-256, lockfile SHA-256, `rustc -vV`, Cargo version, target, profile, flags and
actual clean/locked state. Run from a clean checkout of the exact revision and
set `branch` to the value of `git rev-parse --abbrev-ref HEAD` (`HEAD` for a
detached checkout). The runner checks that live checkout, the lockfile hash and
executable identity; it requires compatible build declarations but cannot
recover the actual compiler, features or flags from the binary. These are
explicitly labelled build attestations. Add these fields:

```json
{
  "release": "T.C.01",
  "artifact": "transitus-c-embedding",
  "prerequisite_revision": "67082c45c14e2d898df8e759f82d23f56c94017a",
  "cargo_features": ["backend-audit"]
}
```

One exploratory process pair has useful route evidence but is not
qualification:

```sh
python3 -B benchmarks/transitus_c/embedding_receipt.py \
  target/release/examples/transitus-c-embedding \
  --build-receipt /path/to/probe-build.json \
  --case closed-root --route reuse --calls 8 --sessions 1 --pairs 2 \
  --phase-pairs 2 --warmup-pairs 0 --output /path/to/exploratory.json
```

On a controlled and appropriately pinned Linux host, keep the default two
separate 100-pair sessions and at least five discarded warmups. Keep
independent execution evidence and samples for every route selected, including
cases that cannot execute strictly. For example, invoke the above script
separately with `--route prepare`, `reuse`, `clone`, and `readmit`. Specify
`--cpu CPU --controlled-host` only when the machine and affinity actually
satisfy that claim. The collector records the host snapshots and same-binary
HIR/HIR A/A calibration; a noisy or shared-host observation is descriptive
only. The first arm reverses across optimizer policies and sessions. Retained
partial pairs are not counted as complete.

The routes deliberately differ:

| Route | Frontend and graph behavior | What the detail pass must witness |
|---|---|---|
| `prepare` | Parse and prepare separately for every call. | Cold executable plan on every VM call. |
| `reuse` | Prepare once and execute the same exact graph throughout. | One miss initially and hits thereafter without another lowering/verification. |
| `clone` | Warm the donor once outside the samples; independently admit each fresh raw clone. | The clone does not inherit the donor's verified executable. |
| `readmit` | Warm once outside the samples; independently readmit the same raw graph before every measured execution. | Raw admission invalidates the earlier generation; every VM call is cold. |

Both backends use fresh host state and exact authored status and output per
call. The probe grants console output but does not grant ambient file, clock
or process authority. An explicit new cancellation token is not inserted
into these uncontrolled fixture runs, since controlled evaluation can change
the numerical path. No result or host authority is cached by the probe.
Details and authenticating schema-2 audit sidecars come from separate
observations. Calls are validated independently, including the excluded seed;
no pooled counters stand in for a missed call. The observed retained executable
count is a graph entry count, not allocator bytes or a count of live values.
The Rust probe retains no previous evaluated outputs.

`eval_ns` measures the host execution call including ingress, startup,
execution and settlement; frontend preparation, raw HIR admission and cloning
have separately labelled clocks. No estimate is produced by subtracting
independently timed runs. Every outer paired sample uses one complete
subprocess per arm. Call observations within a process are not independent
replicates; for a warm route the receipt summarizes the median warm-call time
within each batch before comparing the independent batch pairs. The per-child
peak RSS includes preparation, warm donor/seed and the complete fixed number
of measured calls. The embedding probe leaves RSS null without a validated independent
child launcher; direct Python wait4 can include inherited parent high-water
RSS. When the shared validated Linux launcher is available, the runner
uses separate batch pairs and rejects the launcher watermark instead of
using it as an application sample. Neither dividing peak RSS
by invocation count nor substituting Flux's tracked reservations is valid.

Store raw host conditions, all exact receipts and summaries separately.
No performance claim or cross-platform conclusion follows from a smoke run.

## Exploratory observations on the merged prerequisite

The following is a **single shared-host Linux series on C_BASE**, not a
T.C.01 acceptance receipt, per-phase attribution, or a controlled
performance claim. It used the earlier `flux-transitus-performance-v2`
collector from that revision. The build receipt reports a clean locked
release for `x86_64-unknown-linux-gnu`, Rust 1.85.0
(`4d91de4e4`), Cargo 1.85.0, feature `backend-audit`, and no
additional Rust flags. Both backends used one executable with SHA-256
`5366bbb248bfccf55ad1febe43eb7b5539276d38137ac7cd771fe189ad1409a0`.

From that checkout, the inventory and timings can be reproduced with the
following commands and a matching build receipt:

```sh
cargo +1.85.0 build --locked --release --features backend-audit --bin flux
python3 -B benchmarks/transitus_perf.py target/release/flux \
  --build-receipt build.json --check-only --phase-detail --output inventory.json
python3 -B benchmarks/transitus_perf.py target/release/flux \
  --build-receipt build.json --case fused-comparison --case packed-expression \
  --case packed-contraction --pairs 100 --warmup-pairs 5 --output exploratory-timing.json
```

Each row below contains 100 complete adjacent, order-alternating HIR/VM
pairs after five discarded warmup pairs. These times are the old aggregate
`eval_ns` clock: they include executable admission, startup and output,
and cannot apportion this time among phases. The median ratio is the
ratio of the two arm medians, not the median paired quotient. p95 uses
the 95th ordered sample in each arm.

| Workload | Optimize | HIR median (µs) | VM median (µs) | Median VM/HIR | HIR p95 (µs) | VM p95 (µs) | p95 VM/HIR |
|---|---:|---:|---:|---:|---:|---:|---:|
| Fused comparison | 0 | 2496.938 | 2583.452 | 1.035× | 3267.697 | 3479.932 | 1.065× |
| Fused comparison | 1 | 205.042 | 348.154 | 1.698× | 1016.569 | 1323.479 | 1.302× |
| Packed expression | 0 | 2527.492 | 2624.235 | 1.038× | 3142.191 | 3794.038 | 1.207× |
| Packed expression | 1 | 367.449 | 500.505 | 1.362× | 584.484 | 945.285 | 1.617× |
| Packed contraction | 0 | 16723.764 | 17023.111 | 1.018× | 41668.232 | 43793.331 | 1.051× |
| Packed contraction | 1 | 455.074 | 620.939 | 1.364× | 1082.773 | 1547.023 | 1.429× |

All optimized rows exceed the proposed 1.10× median and 1.20× p95
ceilings in this exploratory series. Unoptimized packed expression also
exceeds 1.20× p95. These are individually visible observations, not noise-
controlled verdicts. Physical RSS, a separate detailed phase distribution,
host affinity, same-binary A/A noise control, and a second independently
started session are missing from this timed evidence. The untimed inventory
did request the older combined attribution; its sample is not a phase
distribution. There is no cross-platform or VM cutover conclusion.

The separate strict ownership preflight attributed **10 of 14** standard
workloads in both optimizer policies, with no HIR re-entry on the accepted
VM runs. The four unavailable end-to-end paths were **closures**, **stream**,
**reconciliation**, and **deferred order**. Both the exact unchanged
8,000-step Machina VII scalar targets, direct scalar and tail recursion,
also completed in strict VM under both policies, with 8,000 tail transfers
per execution. The optimized fused-comparison witness recorded one packed
range formation, one ready comparison commitment and zero replay, with two
startup publications and matching HIR/VM work of 32,062 units. The packed
expression and contraction also matched HIR work at 40,049 and 270,402
units, respectively. Work counts are not timing attribution.

For T.C.05, separate 8,000- and 64,000-element strict stream probes with
a root-local stream consumer witnessed 16,000 and 128,000 total ordered
callback entries and matching returns, respectively (one predicate and one
mapper per demanded element), one stream result publication, zero
reference entries and matching HIR/VM work (112,023 and 896,023 units).
They discarded the loaded result before returning status zero, so this
establishes ownership and reached demand only, not the independent length
and bounded-sum golden needed for timing. A count-only root form was
refused; the direct fold-result version hit the exit-status range at the
small size and the work limit at 64,000. These are exploratory constraints
on the next fixture, not qualified optimization targets.

Raw files were not added to the source tree. Their SHA-256 identities are
recorded here to distinguish these observations from later sessions:

| Record | SHA-256 |
|---|---|
| Build receipt | `2d037d201624de11346243653e9db3447e8e82e1e4fd111c2d498769bc927080` |
| Ownership inventory | `ef74ccadc9a3950e01649300733b4d4e23a8766b53dc3443206571755076036d` |
| Exploratory timing | `dec43ddef7b61ca7af09fc7ae0c464f0c7fb086171ad59ed771d96189f809c00` |
