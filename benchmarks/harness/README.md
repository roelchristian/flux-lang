# Shared performance measurements

The maintained entry point is `benchmarks/run.py`. Ferrum supplies its
standard-library-only sampling, validation, environment and reporting engine.
`benchmarks/manifest.json` inventories the scalable families and authored
applications; correctness oracles live under `tests/oracles/`.

```sh
cargo +1.85.0 build --locked --release
python3 -B benchmarks/run.py target/release/flux
python3 -B benchmarks/run.py --baseline /path/to/baseline/flux --candidate target/release/flux
python3 -B benchmarks/run.py target/release/flux --group tensor --size large
python3 -B benchmarks/run.py --list
python3 -B -m unittest discover -s benchmarks/harness -p 'test_*.py'
```

Development defaults to the medium generated scale, authored reference
cases, optimizer policy 1, five samples or pairs and one discarded warmup.
Use `--case 'matrix-contraction/*'`, `--group`, `--size` or `--policy` to
focus an investigation. `--check-only` exercises validation without timing.
A single executable produces raw elapsed samples and median/MAD; a baseline
and candidate produce alternating paired A/A and A/B series. Neither
ordinary development mode nor a correctness-only run certifies performance.

The runner clears inherited `FLUX_*` settings. `--limit
FLUX_MAX_WORK=2000000`, for example, explicitly applies the same override to
both binaries. Each workload must produce exact independently expected
stdout, status zero and empty stderr through `run-hir`. Generated oracles
use closed-form results or ordinary Python calculations for stable sorting,
grouping, fractions, complex rotations and matrix entries. Authored cases
check their independent Python oracle before sampling.

A separate untimed `flux profile` run validates the same output. Comparative
arms must agree on logical work and I/O bytes; physical tracked storage may
differ and is retained. `--allow-work-change` records an intentional work
model change while making the report ineligible for certification. Errors
and semantic mismatches cannot become speed gains. Fixture, oracle,
dependency, runner and executable hashes bind reports to the bytes used.

Each CLI sample includes process startup, source preparation, evaluation,
output and shutdown. It does not isolate a native kernel or interpreter
loop. [Compilation and prepared execution](../embedding/PHASES.md), [hardware
counters](COUNTERS.md) and [static inspection](INSPECTION.md) are specialist
adapters with distinct boundaries. Tracked capacity is not process RSS;
physical process observations remain separately labelled.

## Controlled analysis

`--mode qualification` selects the controlled measurement procedure. Its
defaults are all generated scales, both optimizer policies, 22 pairs and two
discarded warmups. It requires an explicit baseline and candidate. Merely
selecting the mode supplies no missing build or host evidence.

```sh
python3 -B benchmarks/run.py --mode qualification \
  --baseline /path/to/baseline/flux --candidate /path/to/candidate/flux \
  --baseline-build baseline.build.json --candidate-build candidate.build.json \
  --case 'dense-pointwise/*' --policy 1 --cpu 2 --pairs 22 \
  --controlled-host 'Dedicated host; CPU 2 isolated; frequency fixed; no other jobs' \
  --require-certified --output target/benchmark-results/controlled.json
```

Create the output directory first; `--output` never overwrites a file.
Keep the runner quiet or exclusive, pin one consistent CPU and document
frequency, thermal and competing-load controls actually in place. Prefer
independent repeated sessions before consequential decisions. CPU affinity
requires Linux `taskset`; ordinary timing works without it.

The principal report schema remains `flux-ferrum-timing-v1`. Paired reports
retain nanoseconds in sample order for A/A (baseline versus itself) and A/B
(baseline versus candidate), alternating AB/BA after warmups. Starting order
is reproducibly seeded. A/A estimates the noise floor per workload and
optimizer policy, rather than pooling unrelated cases.

Comparative summaries include per-arm median and median absolute deviation,
median paired log(B/A), and a 95% percentile bootstrap interval stratified by
pair order. The noise floor is the 90th percentile of absolute same-binary
log differences. An A/A interval excluding zero or noise above the declared
`--noise-budget-pct` makes that row inconclusive. Otherwise improvement or
regression requires the entire A/B interval to cross the corresponding
threshold in ratio space (at least 3% by default). Inconclusive does not
establish equivalence. Intervals are per row, not family-wise statements;
shared-host observations may be correlated.

Qualification retains the existing floors: at least 21 pairs with exact
balance (therefore at least 22), positive warmups, explicit host controls,
matching clean locked Rust 1.85.0 build provenance, stable observed CPU
settings, no recorded cgroup throttling and a satisfactory A/A for every
row. Host exclusivity, governor behavior and build attestations cannot be
proven from the report alone. Unknown infrastructure remains unknown. The
separate [VM cutover protocol](../qualification/TRANSITUS.md) additionally
requires its independent ownership, performance and release evidence.

Each build receipt has these required keys, with actual full versions and
hashes substituted:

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

Keep receipts with their immutable binaries. A `ferrum-*` release-derived
profile may be compared to release; debug/profiling builds are ineligible.
Hashes establish byte identity, not authenticated build provenance.
Exit statuses are 0 for a valid report, 1 for execution/verification failure,
2 for invalid arguments and 3 when requested certification fails. Ordinary
shared CI checks schemas and semantics, with no speed gate.
