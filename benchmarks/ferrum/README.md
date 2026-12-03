# Ferrum I / 0.93.01: Mensura timing and correctness

This is the end-to-end starting point for Ferrum, not a competing runtime
benchmark suite. It uses the subprocess, hashing and pairing helpers from
`benchmarks/common.py`. `manifest.json` inventories 17 families with three
scales each and three verified Oeconomia composite scripts. No Flux runtime
or production dependencies change.

## Run

```sh
cargo +1.85.0 build --locked --release
python3 -B benchmarks/ferrum/test_mensura.py
python3 -B benchmarks/ferrum/run.py target/release/flux target/release/flux --check-only
python3 -B benchmarks/ferrum/run.py /path/to/baseline/flux target/release/flux \
  --case 'dense-pointwise/*' --case 'matrix-contraction/*' \
  --policy 1 --pairs 22 --output ferrum-observations.json
```

The two positional executables prepare and run **the same** fixtures and
explicit runtime policy. The default runs both optimizer policies; select
`--policy 0` or `--policy 1` when measuring one regime. No inherited
`FLUX_*`, backend-preview flags or loader-instrumentation settings are used.
`--limit FLUX_MAX_WORK=2000000`, for example, applies an identical explicit
override to both binaries. Host input/output permissions are not added.

Each row requires exact independent expected stdout, status 0 and empty
stderr through `run-hir`. Generated expectations are closed-form sums or
calculated by ordinary Python (independent stable sorting, grouping,
`Fraction`, complex rotations and matrix reference cells). Static scripts
reuse checked-in Oeconomia expectations and execute the corresponding
Python oracle before sample collection. Ordered output in the settlement
fixture exercises action construction, repeat force and typed recovery.

An additional, untimed `flux profile` run per arm must return that same
output. Logical work and I/O bytes must match; physical values such as peak
tracked bytes may differ and are retained separately. For an intentional
revision of the work model, use `--allow-work-change` to report separate
counts and compare fixed completed item counts instead. This mode is
observation-only. Error or semantic mismatches are recorded, never scored as
speed gains.

The scaling corpus covers wide exact scalar arithmetic, real and complex
arithmetic, tail recursion, monomorphic and polymorphic application,
higher-order callbacks, escaping closures, dense and strided arrays,
contraction, stable grading, joins and grouping, exact finance, bounded
stream demand, suspension and typed recovery, and a generated two-module
graph. The three existing composite scripts exercise small tensor-model
building blocks (tensor and residual operations), rolling streams, and
settlement. They are not a benchmark of a complete Bratu or Hamiltonian
solver. Matrix validation checks shape and two independently computed
entries; it is not a substitute for the full numerical oracle suites.

Every sample here includes process startup, preparation/checking, evaluation,
output and shutdown. It does **not** isolate interpreter or native kernel
time. Use the existing phase/oracle harnesses for deeper investigation; the
optional hardware and phase-isolation instruments are separate Ferrum
increments. Resource profiles are not mixed into timing, and their observer
effect is not inferred from this report.

## Controlled analysis versus observations

The JSON schema is `flux-ferrum-timing-v1`. It retains paired nanoseconds in
sample order for A/A (baseline versus itself) and A/B (baseline versus
candidate). Each series alternates AB/BA after discarded warmups. Starting
order is reproducibly seeded. A/A estimates the noise floor per workload and
optimization policy, not one number pooled across unrelated cases.

The report shows per-arm median and median absolute deviation, median paired
log(B/A), and a 95% percentile bootstrap interval stratified by pair order.
The noise floor is the 90th percentile of the **absolute** same-binary log
differences. An A/A interval excluding zero or noise above the predeclared
`--noise-budget-pct` makes that row inconclusive. Otherwise a regression or
improvement requires the entire A/B interval to cross the corresponding
threshold, in either direction. The default threshold is at least 3% in
ratio space. Unresolved does not mean equivalent. Intervals are per row,
not a family-wise confidence statement; observations can be correlated on a
busy host, so do not interpret shared-run bootstrap intervals as throughput
proof.

Ordinary shared runners should run the schema/semantic checks, not enforce
speed claims. To request a controlled report, keep the runner exclusive or
quiet, bind it to a consistent CPU, document frequency, thermal and
competing-load controls, and preserve the raw report. Prefer multiple
repeated sessions before a consequential decision. Only report controls
actually in place:

```sh
python3 -B benchmarks/ferrum/run.py /path/to/baseline/flux /path/to/candidate/flux \
  --baseline-build baseline.build.json --candidate-build candidate.build.json \
  --case 'dense-pointwise/*' --policy 1 --cpu 2 --pairs 22 \
  --controlled-host 'Dedicated host; CPU 2 isolated; frequency fixed; no other jobs' \
  --require-certified --output ferrum-controlled.json
```

CPU affinity requires Linux `taskset`; timing without affinity works without
it. Qualification requires at least 21 pairs and exact balance (therefore at
least 22), positive warmups, explicit host controls, matching clean locked
Rust 1.85.0 build provenance, stable observed CPU settings without recorded
cgroup throttling, and a satisfactory A/A per row. If available, the report
records host affinity, model, load, frequency bounds and cgroup data. A runner
cannot prove host exclusivity, governor behaviour or truth of receipt
attestations; unknown infrastructure details stay unknown and should be
treated accordingly. The binary, lockfile, exact fixture/dependency/oracle
bytes and runner source hashes distinguish the artifacts used even when
nominal Flux version strings match.

Each build receipt is JSON with these exact required keys (full versions and
hashes shown symbolically here):

```json
{
  "schema": "flux-ferrum-build-v1",
  "revision": "<full 40-hex git revision>",
  "binary_sha256": "<64-hex SHA-256 of this executable>",
  "cargo_lock_sha256": "<64-hex SHA-256 used for this build>",
  "rustc_vv": "<full rustc +1.85.0 -vV output>",
  "cargo_version": "<cargo +1.85.0 --version output>",
  "target": "x86_64-unknown-linux-gnu",
  "profile": "release",
  "rustflags": [],
  "locked": true,
  "clean": true
}
```

Keep build receipts with the binaries. A `ferrum-*` release-derived profile
may be attested and compared to release; a debug/profiling build is not
eligible. Hashes bind reports to bytes, not to an otherwise unauthenticated
build claim. Without both receipts or controlled measurements, CI and
local smoke runs remain observations. Exit status: 0 for a valid report
(including observation-only reports), 1 for failed execution or verification,
2 for argument errors, and 3 when requested controlled qualification fails.
`--output` never overwrites an existing file.
