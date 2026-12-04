# CI timing baseline before workflow consolidation

These are successful GitHub-hosted runs from 4 December 2026, inspected against
main `a209da9`. The most recent successful main Rust job took **381 seconds
(6m21s)** on its runner, or 383 seconds for the workflow. The earlier PR #351
and #352 observations remain below to show runner/build variability rather
than selecting only the slower 520-second PR result.
[ci-baseline.json](ci-baseline.json) retains the API timestamps,
Cargo completion events, source URLs and metric definitions. No new workflow
was dispatched for this audit.

| Observation | PR #351, `a796d8e` | PR #352, `3388531` | Latest main, `a209da9` |
| --- | ---: | ---: | ---: |
| Rust job runner wall time | 440 s | 520 s | 381 s |
| Extended job runner wall time | 163 s | 150 s | Not paired |
| Critical path across both jobs | 440 s | 520 s | Not paired |
| Sum of both jobs' runner wall time | 603 s | 670 s | Not paired |
| Extended finished before Rust | 277 s | 369 s | Not paired |
| Rust workflow run duration from timing API | 443 s | 522 s | 383 s |
| Extended workflow run duration from timing API | 165 s | 153 s | Not paired |

The Rust job is the critical path in both paired PR observations. The two workflows
started concurrently and each contained one job. Rust's job dispatch interval
was two seconds for PR #351 and one second for PR #352; extended's was two
seconds in both. These intervals use job creation/start timestamps, rather than
claiming a complete measure of queue or provisioning time. Runner wall time
excludes the preceding dispatch interval. Workflow timing includes additional
dispatch/finalization time. The latest main job ran from 12:29:03 to 12:35:24 UTC,
with a one-second job dispatch interval. Only its Rust workflow was inspected;
no unobserved companion job is included in the main totals.

All five timing responses report `billable.UBUNTU.total_ms = 0`, while recording
nonzero workflow durations. This is the API's billing field for these public
repository runs; it does not mean the runners consumed zero time. This audit
does not estimate an invoice or convert summed runner seconds to billed minutes.

## The critical path is dominated by builds

| Rust job step | PR #351 | PR #352 | Latest main |
| --- | ---: | ---: | ---: |
| Tests, including cold build | 157 s | 170 s | 121 s |
| Default Clippy | 40 s | 44 s | 32 s |
| Backend audit Clippy and targeted tests | 107 s | 137 s | 100 s |
| Release build | 112 s | 142 s | 102 s |

Cargo's first test-profile completion reports 88 seconds for PR #351 and 131
seconds for PR #352. The log interval from that completion to the next Clippy
step falls from **69.016 to 38.393 seconds**, about 44.4%. That interval includes
test processes, their startup and output after the initial build. Ordinary test
execution became shorter in these observations, while the complete Rust job
became 80 seconds longer. On latest main, Cargo's initial test build reports
95 seconds, followed by a **26.225-second** post-build test interval. Its full
Rust job is 139 seconds faster than PR #352. These variations reinforce the
need to report multiple hosted-runner observations.

Across all six Cargo build/check/test invocations in the Rust job, Cargo's
reported build durations sum to approximately **342.73, 449.50 and 326.18 seconds**:

| Cargo invocation | PR #351 reported duration | PR #352 reported duration | Latest main |
| --- | ---: | ---: | ---: |
| Default `test --all-targets` build | 88 s | 131 s | 95 s |
| Default `clippy --all-targets` | 40.08 s | 43.75 s | 32.16 s |
| Backend-audit `clippy --all-targets` | 28.00 s | 31.86 s | 23.66 s |
| Backend-audit tooling test build | 34.53 s | 53.11 s | 39.37 s |
| Backend-audit library test build | 41.12 s | 48.78 s | 34.99 s |
| Release build | 111 s | 141 s | 101 s |

These durations include Cargo orchestration, dependencies, code generation and
linking; they are not compiler CPU measurements. Minute-formatted durations are
rounded in Cargo's output. They account for about 78%, 86% and 86% of runner wall
time respectively. Remaining test deletions alone cannot address that cost.

The extended examples step takes 142 and 108 seconds, including release build
durations of 137 and 105 seconds. PR #352 additionally builds the compiler test
target in 5.13 seconds and data target in 8.05 seconds, then executes the newly
required scale qualifications. Its release Flux build for independent oracles
is already fresh and takes 0.03 seconds. Expanded independent oracle steps take
six and four seconds respectively. The examples step's name therefore should
not be read as 108–142 seconds of example execution.

## Repeated compilation boundaries

The baseline workflows contain no Cargo cache restore/save action. Each Rust
job builds default test targets, default Clippy metadata, backend-audit Clippy
metadata, feature-enabled tooling/library test targets and a release artifact.
The concurrent extended job independently builds release Flux and its release
test targets for the same SHA. The release build in the Rust job and the first
release build in extended are observable repeated source/build work on separate
runners.

Configuration distinctions remain important: default and `backend-audit`
compilation are different feature configurations; a library unit-test harness
has `cfg(test)` while the library linked by an integration target does not.
Cargo's `Compiling flux-lang` line identifies build work in that invocation,
but does not reveal an exact rustc process count or prove every target was
rebuilt. The two sequential backend test commands build different harnesses.

The runner labels also differ: Rust's `ubuntu-latest` resolved to **Ubuntu
26.04**, while extended used **Ubuntu 24.04**. Reusing binary artifacts requires
an explicit platform compatibility decision. Cache/artifact identities must
distinguish OS/target, toolchain, Cargo lockfile, profile, features and relevant
build flags; sharing a directory name alone is insufficient.

## Implications for the next change

The largest measured opportunities are to avoid independently building the
same-SHA release artifact twice, to run independent compilation branches in
parallel, and to reuse compatible dependency/build outputs. Parallel jobs may
shorten the gate's critical path while leaving summed runner time unchanged or
higher. Consolidating release-dependent smoke checks with the existing release
qualification build can reduce repeated work, provided the required PR gate and
change triggers still enforce every current check.

Preserve default/feature coverage, exact-name qualification guards, independent
oracles and failure propagation when changing the graph. Measure the resulting
workflow on GitHub, including a cold-cache run and a compatible-cache run. These
three Rust observations use different revisions and independent hosted
runners; they are evidence of where time was spent, not a controlled estimate
of the benefit of a proposed cache or job split.

Sources: [PR #351 Rust](https://github.com/roelchristian/flux-lang/actions/runs/47319796793/job/144996042318),
[PR #351 extended](https://github.com/roelchristian/flux-lang/actions/runs/47319796832/job/144996043538),
[PR #352 Rust](https://github.com/roelchristian/flux-lang/actions/runs/47332848534/job/145040630781),
[PR #352 extended](https://github.com/roelchristian/flux-lang/actions/runs/47332848565/job/145040631705),
[latest main Rust](https://github.com/roelchristian/flux-lang/actions/runs/47334645335/job/145046810513).
