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

- For ordinary CLI and phase evidence, use `benchmarks/qualification/transitus_perf.py`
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
python3 -B benchmarks/qualification/transitus_c/embedding_receipt.py \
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

## Outstanding qualification and fixture constraints

Controlled performance qualification remains outstanding. The prerequisite's
shared-host exploratory measurements did not satisfy the optimized median and
p95 ceilings. They omitted physical RSS, independent phase distributions,
affinity, same-binary A/A noise control and a second session; they cannot
certify performance or cross-platform readiness. The
[original observations](https://github.com/roelchristian/flux-lang/blob/b174e44e76b60b4f2216bdaf46ddd76be99978f7/benchmarks/transitus_c/T.C.01.md#exploratory-observations-on-the-merged-prerequisite)
remain available in Git. Retain failed rows when collecting replacement
evidence; a new collector does not turn old failures into passes.

The prerequisite's unavailable strict end-to-end paths included closures,
stream, reconciliation and deferred ordering. Recheck current ownership
rather than omitting unavailable rows or assigning a timing to a refusal.
For the cheap-callback stream fixtures, the 8,000/64,000-element controls
witnessed 16,000/128,000 ordered entries and returns and one publication, with
work of 112,023/896,023. Their loaded result is discarded before status zero;
those counts establish reached demand and ownership, not the independent
length and bounded-sum golden required for qualification timing. Count-only
roots were refused, and direct fold-result variants met exit-status/work
limits. Any replacement must deliberately supersede that measurement contract.
