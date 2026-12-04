# PR CI build consolidation

The [hosted baseline](ci-baseline.md) identifies compilation as the principal
PR bottleneck. PR #352's Rust job took 520 seconds, including about 449.5 seconds
reported by Cargo for builds/checks. Its concurrently running extended workflow
took 150 seconds and independently compiled release Flux. The subsequent main
run took 381 seconds, illustrating hosted-runner variability.
These are observations on different hosted runners, not controlled performance
qualification or a billing estimate.

## Gate graph and retained checks

`ci.yml` keeps its push-to-main and unconditional PR triggers. Four independent
lanes run on pinned Ubuntu 24.04:

| Lane | Checks |
| --- | --- |
| Quality | Rust formatting, execution-ownership census, all tools, benchmark harness, qualification and Transitus C Python contracts; explicit GNU ELF prerequisites |
| Default | All-target tests and Clippy without developer features |
| Backend audit | All-target Clippy with `backend-audit`, precompiled library/tooling test harnesses, original ownership audit and injected-reference filters |
| Release qualification | One release build, every former Rust CI release/oracle/Transitus/quota gate, all six exact-name guarded scale/matrix tests, expanded numerical/relational oracles and evidence artifacts |

The final `Rust 1.85 / ubuntu-latest` status preserves the pre-existing check
name for repository rules. It always runs and explicitly requires all four
dependencies to succeed. Failure, cancellation and unexpected skips fail the
gate. The runner label in that legacy status is not a floating platform choice.
Superseded PR runs are cancelled; distinct main pushes remain uncancelled.

`extended.yml` calls the same qualification workflow weekly and manually.
It no longer starts a second independent release build on PRs. The focused
benchmark and Fabrica workflows remain manually dispatchable; their complete
Python suites now run unconditionally in quality. Full tools discovery includes
the Fabrica driver previously missed by `test_fabrica_*.py`, and avoids missing
checks when supporting examples or collector inputs change outside path filters.

Qualification still checks that each ignored test exists before execution and
archives revision, compiler identity, listings, raw scale/matrix logs and JSON
oracle reports. Same-build numerical/Transitus calibration remains explicitly
non-certifying; receipt-free cutover still fails closed. Default and audit
feature configurations remain separate. No language, runtime, resource, oracle
or release acceptance criterion is removed.

## Build and cache policy

The shared setup action pins Rust 1.85 and the Rust dependency-cache action to
a verified immutable commit. Cache identities include lane, OS/architecture,
toolchain, Cargo manifests/lockfile, configuration and relevant build environment.
Only successful pushes to main save caches. PRs restore compatible entries and
execute every check; workspace crates and binaries are not retained as cache
substitutes for compilation. Failed runs do not publish shared cache entries.

CI disables incremental compilation and development/test debug symbols to
reduce disposable build output. Optimisation levels, debug assertions and
overflow checks retain their Cargo defaults. Release compilation retains its
original settings. This profile choice applies only to hosted ordinary CI;
Concordia's fresh candidate builds, cross-platform receipt collection and
controlled performance qualifications retain their existing policy.

Parallel lanes can reduce elapsed time while increasing summed runner time.
Dependency caching can help later compatible runs but has no demonstrated warm
benefit until an actual restore is measured. Hosted timing is evidence about
workflow scheduling, not a replacement for controlled performance gates.

## Validation

On the unchanged production/test sources, Rust 1.85 with the CI environment and
a fresh `/tmp/flux-ci-debug0` target directory passed all 2,445 ordinary tests
(seven ignored, unchanged). The build plus tests took 124.73 seconds locally;
the target occupied 824 MB before Clippy. These are local observations without
a matched local control, so no speedup is inferred from them. All four Python
discovery roots passed: 204 tests total, including four optional-interpreter
skips in the benchmark harness. GNU ELF prerequisites were present.
Formatting, default/audit all-target Clippy, both precompiled audit harnesses,
23 backend ownership tests and the injected reference-bridge witness also
passed with the CI environment.

Actionlint 1.7.12 and embedded Bash syntax checks passed. Directed execution of
the final gate accepted all-success and rejected each failed, cancelled, skipped
or missing dependency. The workflow mapping retains every original runtime
command, six exact-name guards, calibration identity/refusal checks and evidence
upload.

The [successful cold-cache PR run](https://github.com/roelchristian/flux-lang/actions/runs/47337937104)
at `e752902` passed all four lanes and the final aggregate. All three compiled
lanes reported `No cache found`; quality bypassed the dependency cache.
[ci-optimised.json](ci-optimised.json) records job and step timestamps; the
immutable pre-change API evidence remains in [ci-baseline.json](ci-baseline.json).

| Metric | Latest main | PR #352 baseline | Optimised PR |
| --- | ---: | ---: | ---: |
| Rust workflow duration | 383 s | 522 s | **152 s** |
| Earliest job start through final gate | 381 s | 520 s | **149 s** |
| Summed observed runner wall time | 381 s (Rust only) | 670 s (Rust + extended) | **405 s** (all five jobs) |

The new workflow took **60.3% less elapsed time than latest main**, and 70.9%
less than PR #352. Summed runner time fell 39.6% against that paired PR baseline.
Against main's narrower single job it increased 6.3%, while adding full Python
contracts, all six extended cases and expanded oracles. Different hosted
runners and the change from Ubuntu 26.04 to pinned 24.04 prevent attributing the
entire difference to one setting or treating these observations as a forecast.

The quality/default/audit/release lanes took 37/122/103/140 seconds respectively;
the aggregate took three seconds, following a six-second dispatch gap. The
release lane passed every exact-name guard and scale case, independent oracle,
Transitus calibration/refusal and quota smoke, then uploaded its evidence.
The first setup-only attempt failed because a composite input rejected
`success()`; the repaired action uses its own successful-job postcondition and
the supported event/ref expression. That failed attempt is excluded from the
successful-run comparison. Warm-cache savings are not yet measured.
