# Transitus B.15: same-release execution attribution

Run one pinned release executable as **explicit HIR** and **explicit VM**.
Both arms use the same binary, source, stdin, runtime limits and optimization
policy. The harness visits both policies. It never treats Preview, a fallback,
or the continued presence of the explicit HIR backend as a timing result for
the VM.

From the repository root, use a clean, locked, pinned Rust 1.85 release build
with `backend-audit`. Supply its `flux-ferrum-build-v1` receipt (see the
[Ferrum measurement instructions](../harness/README.md)) and add its exact
`cargo_features` array. The receipt attests revision, toolchain, target,
feature set and profile; the runner binds it to the supplied executable's
SHA-256 and checks that the binary and receipt did not change during the run.

```sh
python3 -B benchmarks/qualification/transitus_perf.py target/release/flux \
    --build-receipt /tmp/flux-release.json --case closed-root --check-only
python3 -B benchmarks/qualification/transitus_perf.py target/release/flux \
    --build-receipt /tmp/flux-release.json --pairs 100 \
    --output /tmp/transitus-performance.json
python3 -B -m unittest discover -s benchmarks/qualification -p transitus_perf_test.py
```

Without `--case` the suite includes short roots, recursion, closures,
ordered callbacks, existing dense/packed, relational and stream cases, and
the composed query/stream/fold/packed witness. An unsupported case is an
**incomplete row**, not an omitted benchmark or a poor VM timing. Explicit
case filters list omitted workloads. `--check-only` stops after attribution,
with latency explicitly unqualified.

### Evidence and clocks

* Before sampling each workload/policy, ordinary CLI, `phases` and
  `profile` each run separately under audit. The VM sidecar must prove
  strict VM-only execution with no recursive evaluator entry, fallback,
  refusal or unsupported ingress. The HIR sidecar must positively witness
  reference execution and no VM entry. Every route must match exact
  fixture output, and the ordinary and profile commands also check the
  authored action status. `phases` discards that status by design.
* Required operation witnesses come from the current strict schema-2
  emitter, not legacy labels. The standalone fold requires exactly two
  verified seeded publications (one nonempty fold and one empty fold).
  The composed workload requires one seeded publication, exact query and
  stream callback entries/returns and publications, and exactly one
  optimized packed commit (zero without optimization), with no replay.
  The old `strict_fold_vm_returns` counter observes a different bridge,
  not the verified seeded continuation. Publication is not a per-stage
  counter; the report lists reducer prefix/element entries and returns
  as unavailable evidence. An end-to-end attributable row alone does not
  certify a particular shape check, sort, window, scan, map callback or
  standalone packed/fused fast path. The short contextual traversal case
  runs the unmodified `traversatio_v/owned-contextual.flx`: six owned and
  published traversals, eight callback entries and returns, and six host
  leaf returns. It checks the authored exit status and exact output,
  including empty inputs and early Optional/Result failure.
* The untimed profiles must agree on logical work and I/O counters.
  For the contextual traversal fixture both profiles must also record
  exactly 178 authored work units. Tracked peak bytes and the other
  counters are retained; they are not physical process RSS. Sidecar and profile work is never included in a
  timed sample.
* After discarded warmups, adjacent pairs alternate HIR→VM and VM→HIR.
  The first order reverses between the two optimizer policies. The
  report retains every complete timed pair and its order. If a timed arm
  fails or is interrupted, it retains earlier pairs and any completed
  arm of the final pair separately; that partial pair never contributes
  to a latency statistic. Descriptive ratios are medians of the adjacent
  paired VM/HIR quotients on each available clock.
* `cli_wall_ns` includes the entire ordinary script subprocess, from
  spawn through captured output and exit. It excludes audit, resource
  profiling and optional phase instrumentation. It keeps the workload's
  stdin and authored result status and inherits the same working
  directory as the untimed CLI witness. Fixtures must supply one script
  file and no script arguments: the required `phases` route does not
  accept the ordinary CLI's `-- ARG` suffix.
* `wall_ns` measures the entire `phases` subprocess, including startup,
  captured output, phase reporting and process exit. The CLI reports its
  own file/module load and parse, resolution, inference, HIR elaboration,
  and aggregate evaluation nanoseconds. Aggregate evaluation still
  includes executable lowering/verification, runtime initialization,
  execution, effects and output rendering. The harness does not subtract
  other clocks to invent any of these subdivisions or a startup estimate.
  Separate, opt-in executable admission and startup attribution is
  described below. Cold process boot, effects-free steady-state, standalone
  rendering, and portable per-child physical RSS remain unmeasured.
* Reports retain artifact/source hashes and before/after host metadata.
  Measurements on a shared or uncontrolled host are engineering evidence,
  not controlled performance qualification.

### Latency decisions

Workload classes are fixed by authored input size, not inferred from
observed durations. Apply each gate to each workload independently, under
both optimization policies.

| Workload class | Authored cases | Clock, threshold and sample minimum |
| --- | --- | --- |
| Short | `closed-root`, `controller`, `closures`, `fold`, `structure`, `ordinary-suspension`, `stream`, `reconciliation`, `contextual-traversal`, `composed-query-stream-fold-packed` | Median of the signed adjacent-pair deltas VM − HIR on ordinary CLI `cli_wall_ns` ≤ 2,000,000 ns. At least 30 complete pairs. |
| Long | `packed-expression` and `fused-comparison` (8,000 elements each), `packed-contraction` (64×64), `deferred-order` (6,000 rows) | Ratio of VM p95 to HIR p95 on aggregate `eval_ns` ≤ 1.20. At least 100 complete pairs. |

The default is 100 pairs per case and policy; the requested count must be
even. Thirty pairs give a coarse paired central-latency sample; 100 give five observations
above the nearest-rank p95 point. These are protocol floors, not confidence
intervals. Sort each long-workload arm separately and take the observation
at one-based rank `ceil(95*n/100)`. This is not the p95 of paired
quotients. Compare the exact underlying measurements to the thresholds,
without rounding. A passing median cannot waive a failing long tail.

Report schema `flux-transitus-performance-v2` includes each rule,
requested and observed pair counts, the relevant statistic where available,
and the verdict `pass`, `fail` or `unqualified`. Missing, interrupted,
insufficient and invalid timed samples are unqualified for the affected
series. Invalid strict ownership or work evidence prevents timing that
series. A complete measured threshold breach makes the run exit 1
(`latency-threshold-exceeded`); missing evidence makes it exit 1
(`incomplete`), preserving any separately observed threshold breach.
Optional attribution failures are separately reported and exit 1 without
invalidating completed timing observations. A successful audit-only run
can exit 0 without qualifying latency. Invalid artifacts or arguments exit 2.

The short clock is whole-process latency, not pure startup. The long
clock is aggregate evaluation, not isolated steady state. Neither gate
substitutes for the separate per-workload ≤ 1.10× execution-median
requirement or physical RSS qualification, neither of which this latency
report evaluates. The short contextual traversal fixture does not qualify
longer contextual or composed applications. A clean run qualifies only the
selected latency series; it is not a B.20 receipt and does not authorize T.13.

### Optional runtime phase attribution

Use `--phase-detail` for two *separate* successful `phases` runs per
workload and policy, after the ordinary audit/resource checks and paired
timings. These runs are not timing samples, and their measurements cannot
fill a missing ordinary pair. The CLI contract is opt-in via
`FLUX_TRANSITUS_PHASE_DETAIL=1`, emits `runtime_phase_schema=1` as a
tab-separated row, and leaves the five original phase rows intact.
Uninstrumented pairs, audit runs and resource profiles never opt in.

| Additional timing key | What was actually measured |
| --- | --- |
| `executable_admission_ns` | Actual executable lowering, verification, startup-view admission and root selection. Explicit HIR omits it. |
| `runtime_startup_ns` | Runtime scope/evaluator creation, callable installation and eager initializer execution. |
| `root_execution_ns` | Actual root construction and action execution, inclusive of callbacks, script rendering and host effects. |

These intervals do not overlap each other or the frontend clocks; each is
part of the parent `eval_ns`, not a time to add to it. Finalization and
the host's `finish()`, including the entry exit-status check, remain in
the remainder. The root observation is not
steady-state execution with rendering/I/O removed; script rendering,
process boot and RSS are not separately measured here. Reached clocks may
read zero at the platform's resolution. Entryless or failed executions do
not attest a partial phase report.
