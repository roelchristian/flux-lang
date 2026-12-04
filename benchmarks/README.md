# Flux benchmarks

This suite measures performance. `manifest.json` is the inventory of 27 permanent
workload definitions: 17 parameterized families and ten authored applications.
Independent numerical, relational and semantic checks live in
[`tests/oracles`](../tests/oracles/README.md) and the Rust test suites.

## Ordinary development

From the repository root:

```sh
cargo build --locked --release
python3 -B benchmarks/run.py target/release/flux
python3 -B benchmarks/run.py --baseline ./baseline/flux --candidate target/release/flux
python3 -B benchmarks/run.py target/release/flux --group tensor --size large
python3 -B benchmarks/run.py --list
```

Development runs need no build receipts. They use the medium generated inputs,
authored applications, optimization policy 1, one discarded warmup and five
samples (pairs for comparisons). `--size small|medium|large|all`, `--group`,
`--case GLOB`, `--policy`, `--pairs` and `--warmup` narrow or extend an investigation.
`--check-only` validates outputs and resource profiles without timing.

JSON output records the binary and fixture hashes, host settings, raw observations
and summaries. Save generated reports under the ignored `target/` or
`benchmarks/results/` directories with `--output`; existing output files are never
overwritten. Historical Flux dialects should be measured at their corresponding
Git revisions.

## Interpreting measurements

The ordinary runner measures CLI wall time, including process startup, loading,
execution and captured output. It validates exact output before and during
sampling, isolates Flux environment settings, and alternates comparison order.
Comparisons include A/A noise calibration. Work counters and tracked allocation
profiles describe the runtime's accounting; they are not operating-system RSS.
Single-binary runs report observations without comparative regression claims.

In-process preparation, admission and executable reuse have different clocks.
See the [embedding procedures](embedding/PHASES.md) and
[harness procedures](harness/README.md) for phase measurements, optional Linux
counters and binary inspection. Keep these measurements separate from CLI
latency and from the qualification collector's per-child peak RSS.

## Controlled qualification

`--mode qualification --baseline A --candidate B` enables the Ferrum procedure:
all scales, both policies, 22 pairs and two discarded warmups by default. Build
receipts, explicit host controls, noise checks and `--require-certified` retain
their [fail-closed requirements](harness/README.md). Merely selecting this mode
does not certify a result.

VM cutover additionally requires the existing
[Transitus gate](qualification/TRANSITUS.md),
[performance evidence](qualification/TRANSITUS-PERFORMANCE.md), route and closure
checks. Observations, incomplete evidence and threshold failures remain distinct.
HIR is still the production default; this cleanup supplies no cutover evidence.

Programme C's manifest remains byte-for-byte pinned. Its fixture identities in
`initium_ii/`, `fluxus_b08/`, `nucleus_ii/` and `transitus/closed-root.flx` are
temporary layout exceptions. Qualification helpers and their strict contracts
remain in `qualification/` until the transition milestones permit retirement.
The PGO manifest in `pgo/` keeps training, tuning and held-out workloads separate.

## Maintenance policy

- Add a permanent workload only for a performance concern the existing corpus
  cannot measure adequately. Prefer extending a family or its scale parameters.
- Reuse `harness/` for process execution, environment isolation, validation,
  sampling and results. Add specialist adapters only for a distinct methodology.
- Keep semantic correctness and independent numerical models in tests. Authored
  performance applications may be shared by tests, PGO and qualification.
- Keep temporary optimization experiments and their results in the PR discussion.
  Remove completed experiments at programme closure; Git is the historical archive.
- Retain release evidence as release artifacts. Remove transitional collectors
  only after their qualification obligations have been discharged.

Review these rules in ordinary code review. Harness contract tests and existing
correctness checks are sufficient; a new programme needs no new report framework.
