# Transitus D — Consummatio

**NO-GO.** The production default remains HIR. This programme qualifies a
single integrated VM candidate; T.13 changes the default only after
qualification, and T.14 retires recursive evaluation separately.

The authoritative acceptance requirements are
[`transitus-d-contract.json`](transitus-d-contract.json), version 1. Its
twelve gates are mandatory, without a weighted score. The finite initial
[`blocker register`](transitus-d-blockers.json) began with ten obligations with
reproduction instructions, violated gates and measurable closure criteria.
Each T.D.01–10 deliverable corresponds to one planned reviewable PR. This
working-tree implementation supplies qualification infrastructure, not ten
completed deliverables or release evidence.

The [execution remediation record](consummatio-remediation.md) documents
subsequent runtime fixes and evidence. Independent review added D-B11 for
a verifier descriptor-pool bound defect, D-B12 for rigid record-type
equivalence, D-B13 for missing runtime-refusal evidence, and D-B14 for
transitive legacy demand in a Preview startup claim. Their
remediations require integrated review; adding a genuine defect does not
waive any of the twelve mandatory acceptance requirements.

The architecture requirement is general VM execution: every supported
executable checked HIR variant and execution edge needs generic lowering.
Declining a specialization must use ordinary VM instructions or VM-owned
continuations. A newly observed composition must not require another
eligibility cohort. HIR remains the checked representation. Leaf kernels
may be shared; native operations invoking authored computations must return
to VM scheduling. General lowering and continuation closure remain open.

## Responsibilities and change control

Implementation owns compiler/runtime remediation. Semantics owns generated
and fixed differential cases and minimized regressions. Performance owns
cost attribution, allocation analysis and controlled measurements.
Qualification reviews the integrated source and evidence independently;
it must not certify implementation it authored. Each review failure must
name an obligation, exact reproduction and closure criterion.

Only changes discharging a named blocker belong in Consummatio. Register
style concerns, speculative optimizations and unrelated refactoring
separately. A new semantic or safety defect is always blocking, even outside
the anticipated corpus: add it to the finite register with reproduction and
closure criteria. Requirement changes need a new contract version and
independent review. Contract/register hashes invalidate older receipts;
they cannot silently qualify a changed contract or candidate.

## Structural qualification artifact

The opt-in `vm-only-qualification` Cargo feature compiles out the recursive
HIR expression dispatcher, block interpreter and action interpreter.
Shared helpers that request a legacy entry encounter a failing stub before
evaluation; that refusal remains a failed ownership gate. This build
resolves Default to VM and rejects HIR and Preview at runtime ingress.
Ordinary builds retain their existing default. The qualification feature
does not expand lowering or make currently unsupported inputs executable.

Use a separate target directory; the normal reference-oriented suite is
deliberately incompatible with an artifact that cannot select HIR:

```sh
CARGO_TARGET_DIR=/tmp/flux-vm-only cargo +1.85.0 test --locked \
  --features backend-audit,vm-only-qualification --test tooling vm_only_qualification
CARGO_TARGET_DIR=/tmp/flux-vm-only cargo +1.85.0 test --locked \
  --features backend-audit,vm-only-qualification --lib transitus_b14_injected_reference_bridge
```

The second test injects a real legacy bridge into an admitted VM call.
Successful selected-program tests do not close D-B02–05: the full supported
corpus must execute with the reference dispatcher absent. Reference-only
adapters retained by shared modules currently produce dead-code warnings in
this special artifact.

## Reuse the existing qualification suites

The existing [Transitus cutover runner](../benchmarks/qualification/TRANSITUS.md),
[performance protocol](../benchmarks/qualification/TRANSITUS-PERFORMANCE.md),
[ownership](../benchmarks/qualification/TRANSITUS-OWNERSHIP.md),
[closure](../benchmarks/qualification/TRANSITUS-CLOSURE.md), routes, source census and
[Concordia](concordia-v.md) remain the sources of execution evidence.
The [typed differential generator](consummatio-semantics.md) supplements
them. It does not replace the pinned historical HIR oracle or controlled
cancellation/resource tests. Missing generator coverage stays unqualified.

Use the unfiltered performance corpus: 14 existing whole workloads plus
the five additional manifest workloads, both optimizer policies. Repeated
fresh-process sessions need at least 100 complete adjacent alternating
pairs, five discarded warmup pairs, pinned CPU and an explicitly controlled
host, with all mirrored A/A controls within 3%. The execution and physical
RSS median limits are 1.10; long p95 is 1.20; short median additional
ordinary CLI latency is 2 ms. Independent phase samples cannot fill missing
timing observations. Before/after snapshots also cannot prove continuous
host isolation; that remains a host attestation and review obligation.

The performance receipt now retains refused-workload source/commands,
host controls for each session, and a cost decomposition. Lowering,
verification and startup have direct clocks. Frame construction, operand
representation, native callback preparation, kernel-only execution and
publication costs remain explicitly unmeasured; inclusive root execution
is not an invented kernel clock.

## Accepted-evidence archive

Show current obligations without fabricating a receipt:

```sh
python3 -B benchmarks/qualification/consummatio.py --candidate "$(git rev-parse HEAD)"
```

Exit 1 and twelve unqualified gates are expected without accepted
evidence. This command never executes Flux or issues GO. Exit 0 with a
real accepted review means its D evidence was accepted; the executable
Transitus cutover runner must still pass. Its output retains NO-GO until
that final execution.

The independent JSON receipt has schema `flux-consummatio-review-v1`:

* `candidate_revision`: one exact full integrated Git SHA.
* `contract_sha256`, `blocker_register_sha256`: the exact authoritative
  files, not rewritten copies of the requirements.
* `binaries`: exactly `reference`, `candidate`, `reference_probe` and
  `candidate_probe`, with the same SHA-256 values as the existing Transitus
  build receipt. The reference is the pinned historical oracle.
* `implementation_authors`: nonempty identities; `reviewer`: a distinct
  identity. Organizational independence must be established outside this
  script; names alone are not authentication.
* `artifacts`: named objects with `path` relative to the receipt,
  `sha256`, `kind`, `candidate_revision` and `binaries`. All files must
  exist and match. Archive them with the raw commands and receipts.
* `gates`: exactly the twelve contract IDs, each with `status` of `pass`,
  `fail` or `unqualified`, and `evidence` artifact IDs. Every passing gate
  needs its declared evidence kinds and a raw `command-log`.
* `blockers`: every registered ID exactly once, `status` `open` or
  `closed`, and `evidence` artifact IDs. A blocker cannot close while any
  of its requirements is failed or unqualified.

A `performance-report` artifact is the existing
`flux-transitus-performance-v3` JSON, with full raw observations.
`validate_qualification_report` recomputes ownership, complete matrix,
resource, latency, execution, physical RSS, A/A noise and session-host
checks against the current pinned corpus. A supplied summary `pass` does
not substitute for these observations. This is validation of archived
observations, not an independent rerun or proof of honest collection.

Other declared evidence kinds are external independent review
attestations, schema `flux-consummatio-attestation-v1`, with matching
`kind`, `reviewer`, `candidate_revision`, `binaries`, `status: "pass"`,
`unresolved: []`, and `evidence` references including an archived raw
`command-log`. Their `requirements` map names the exact gates accepted;
each entry has `status: "pass"`, a concrete `finding` and `reproduction`.
For example, structural review must inspect excluded evaluator bodies,
the qualification build and injected-bridge tests; semantic review must
accept all required semantic dimensions and both oracle comparisons,
not just equal stdout or generator smoke. These are trusted external
review assertions, as with the existing production census. The script
verifies their identity declarations and bytes, not their truth,
authorship, signatures or build provenance.

## Replay the candidate and the default

### Explicit VM on the candidate

Collect historical and ingress evidence **before** independent D review
without changing the production default. Compile the candidate embedding
probe from the same `benchmarks/qualification/transitus/probe.rs` source with the
additional rustc flag `--cfg transitus_candidate` (the historical build
omits that flag). The candidate probe accepts `--candidate-vm` and wraps
all its execution in explicit VM selection. Unknown arguments are rejected.
Then run:

```sh
python3 -B benchmarks/qualification/transitus.py "$REFERENCE/release/flux" "$CANDIDATE/release/flux" \
  --reference-probe "$REFERENCE/transitus-probe" \
  --candidate-probe "$CANDIDATE/transitus-candidate-probe" \
  --qualify-candidate --receipt /archive/matched-builds.json
```

This mode selects `--backend vm` for candidate CLI/REPL/profile/phases and
`--candidate-vm` for the candidate embedding probe; the reference stays
unchanged. It needs exact matched release build identities, not an already
accepted D review or a falsely complete production census. Every audit is
strict. It records named failures and `strict_candidate_evidence_passed`,
always retaining `cutover_eligible: false` and a non-certifying NO-GO verdict.
An optional `--skip-perf` collects only correctness/ingress observations and
leaves `strict_candidate_evidence_passed: false`.

### Actual default with timing disabled

Use `--cutover --skip-perf` to rehearse correctness on a staged build
where `Default` resolves to VM. Both candidate processes run unflagged,
including the embedding probe. Build the probe against the same audited
library as the candidate CLI. The matched release build receipt names
the exact revisions and all four executable digests.

```sh
python3 -B benchmarks/qualification/transitus.py "$REFERENCE/release/flux" "$CANDIDATE/release/flux" \
  --reference-probe "$REFERENCE/transitus-probe" \
  --candidate-probe "$CANDIDATE/transitus-candidate-probe" \
  --cutover --skip-perf --receipt /archive/matched-builds.json
```

The rehearsal uses the pinned HIR oracle and both optimizer policies.
It checks CLI execution, `run-hir`, REPL, embedding, and the `phases`
and `profile` routes with strict ownership audits. Profile comparisons
cover logical resource charges. A passing `cutover-correctness` report
has `default_correctness_passed: true`,
`cutover_eligible: false` and `verdict: "NO-GO"`. For the
`vm-only-qualification` build, that result applies to the feature
artifact. Repeat it against the actual production build for T.13.

### Production cutover

The production gate validates the completed census and independently
accepted D evidence, then replays the semantic, resource, ingress,
strict ownership and performance checks against the actual default.
It requires both receipts.

```sh
python3 -B benchmarks/qualification/transitus.py "$REFERENCE/release/flux" "$CANDIDATE/release/flux" \
  --reference-probe "$REFERENCE/transitus-probe" \
  --candidate-probe "$CANDIDATE/transitus-candidate-probe" \
  --cutover --receipt /archive/build-and-review.json \
  --consummatio-receipt /archive/consummatio-review.json
```

All checks must pass to produce `verdict: "GO"` and
`cutover_eligible: true`. Archive evidence bound to the build that
will ship. T.14 retires recursive evaluation after stabilization.

See the [independent development review](consummatio-review.md) for
reproduced failures and remaining obligations. Controlled production
qualification has not been established in this development environment.
