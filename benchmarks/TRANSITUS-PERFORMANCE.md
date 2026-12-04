# Transitus B.15: same-release execution attribution

Run one pinned release executable as **explicit HIR** and **explicit VM**.
Both arms use the same binary, source, stdin, runtime limits and optimization
policy. The harness visits both policies. It never treats Preview, a fallback,
or the continued presence of the explicit HIR backend as a timing result for
the VM.

From the repository root, use a clean, locked, pinned Rust 1.85 release build
with `backend-audit`. Supply its `flux-ferrum-build-v1` receipt (see the
[Ferrum measurement instructions](ferrum/README.md)) and add its exact
`cargo_features` array. The receipt attests revision, toolchain, target,
feature set and profile; the runner binds it to the supplied executable's
SHA-256 and checks that the binary and receipt did not change during the run.

```sh
python3 -B benchmarks/transitus_perf.py target/release/flux \
    --build-receipt /tmp/flux-release.json --case closed-root --check-only
python3 -B benchmarks/transitus_perf.py target/release/flux \
    --build-receipt /tmp/flux-release.json --pairs 22 \
    --output /tmp/transitus-performance.json
python3 -B -m unittest discover -s benchmarks -p transitus_perf_test.py
```

Without `--case` the suite includes short roots, recursion, closures,
ordered callbacks, existing dense/packed, relational and stream cases, and
the composed query/stream/fold/packed witness. An unsupported case is an
**incomplete row**, not an omitted benchmark or a poor VM timing. Explicit
case filters list omitted workloads. `--check-only` stops after attribution.

### Evidence and clocks

* Before sampling each workload/policy, ordinary CLI, `phases` and
  `profile` each run separately under audit. The VM sidecar must prove
  strict VM-only execution with no recursive evaluator entry, fallback,
  refusal or unsupported ingress. The HIR sidecar must positively witness
  reference execution and no VM entry. Every route must match exact
  fixture output, and the ordinary and profile commands also check the
  authored action status. `phases` discards that status by design.
* Required operation witnesses come from the current strict schema-2
  emitter, not legacy labels. The composed workload checks exact callback
  entries/returns and publications, and exactly one optimized staged packed
  commit (zero without optimization). Where no specialized witness is
  emitted, the row names that missing evidence explicitly. An end-to-end
  attributable row alone does not certify a particular shape check, sort,
  window, scan, map callback or standalone packed/fused fast path.
* The untimed profiles must agree on logical work and I/O counters.
  Tracked peak bytes and the other counters are retained; they are not
  physical process RSS. Sidecar and profile work is never included in a
  timed sample.
* After discarded warmups, adjacent pairs alternate HIR→VM and VM→HIR.
  The first order reverses between the two optimizer policies. Every
  pair includes both complete observations, its order and case identity.
  Ratios are medians of paired VM/HIR quotients, not cutover gates or
  assertions of statistical significance.
* `wall_ns` measures the entire `phases` subprocess, including startup,
  captured output, phase reporting and process exit. The CLI reports its
  own file/module load and parse, resolution, inference, HIR elaboration,
  and aggregate evaluation nanoseconds. Aggregate evaluation still
  includes executable lowering/verification, runtime initialization,
  execution, effects and output rendering. The harness does not subtract
  other clocks to invent any of these subdivisions or a startup estimate.
  Separate compilation-to-executable, initialization, steady-state,
  output, and portable per-child physical RSS remain qualification work.
* Reports retain artifact/source hashes and before/after host metadata.
  Measurements on a shared or uncontrolled host are engineering evidence,
  not controlled performance qualification.

Exit status 1 means at least one selected series is incomplete; the JSON
contains the reason and no timing for that series. Invalid artifacts or
command-line inputs exit 2. A clean run is attributable for the selected
series only. It does not authorize T.13.
