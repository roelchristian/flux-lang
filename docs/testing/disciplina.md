# P.VI.10 — CI tiers and test admission

`TESTING.md` defines six conceptual test owners, admission criteria and the
evidence required for consolidation. The existing five Cargo integration
targets remain intact. Bounded P.VI.04–07 slices now consolidate formatter,
statistics and action-context families and separate builtin inventory from
executable witnesses. Broader assertion-level consolidation and P.VI.09's
transition-dependent retirement remain outstanding.

## Gate mapping

| Baseline gate | Surviving gate |
| --- | --- |
| Tier I gates at the initial `b174e44` baseline | Preserved by the initial tranche, with census tooling unit checks added; the integration of PR #350 adopts its reorganised oracle and qualification commands |
| Complete examples execution matrix | Exact ignored corpus test, every-PR/weekly/manual Tier II and every Tier III Concordia platform job |
| Admission of 2,048 independent generic definitions without a cumulative quota | Original exact fixture retained as ignored scale qualification, every-PR/weekly/manual Tier II and every Tier III platform; fast aggregate-over-limit law remains mandatory in Tier I |
| 100,000-step curried fold and mutual-tail execution; both 120,000-step callback frame/work/memory witnesses | Original exact fixtures and assertions retained as ignored scale qualification, every-PR/weekly/manual Tier II and every Tier III platform; bounded laws and all critical ordinary resource/fault guards remain in Tier I |
| Numerical equivalence smoke (`--cases 2`) | Retained in Tier I; 32 generated sets additionally run in Tier II |
| Algebra, spectrum and exact residual oracles | Retained in Tier I |
| Relational/interchange smoke (`--cases 2 --exchange`) | Retained in Tier I; 32 generated sets plus interchange additionally run in Tier II |
| Backend audit, Transitus fail-closed checks and quotas | Retained in Tier I; Transitus commands now live under `benchmarks/qualification/` |
| Original Mensura calibration check | PR #350 replaces the retired benchmark driver with `tests/oracles/calibration.py`; Tier I retains that exact calibration oracle |
| Concordia candidate collection/reconciliation | Retained; additional examples failure contributes to actual platform matrix failure |
| Controlled release performance and VM closure acceptance | Still required separately; no hosted runner timing or same-build calibration is substituted |

The shared qualification workflow now runs on every PR and push to main from
`ci.yml`, and weekly/manually from `extended.yml`. One release build serves both
Tier I release checks and the larger qualification cases. The numerical and
relational commands retain their existing `--cases`, `--report` and `--exchange`
interfaces. All callers list and verify each exact ignored test name, so zero
matching tests cannot silently pass. The type-admission name is
`type_admission::many_independent_generic_definitions_do_not_share_a_cumulative_type_quota`.
Tier I retains the noncumulative-quota law over 64 independently typed identities
of tuple width 128, together with forged-HIR and illegal-expansion rejections.
The scale case's 2,048-definition acceptance criterion is unchanged.

The workflows also name these four data scale tests explicitly:

- `urgent_callback_frames::a_hundred_thousand_curried_fold_steps_fit_the_default_work_budget`
- `tail_execution::checked_tail_calls_reuse_scalar_activations_through_lexical_closures_and_tuple_apply`
- `tail_execution::synchronous_callbacks_do_not_pin_locally_promoted_call_frames`
- `tail_execution::synchronous_callback_frames_stay_bounded_without_reducing_logical_work`

Each retains its original input size, output, work, frame and memory assertions.
Tier I keeps the 10/1,000-step fold/scan/reduce exact-work law, the 1,024-step
mutual-tail law, and 100/1,024-step callback work/frame/memory laws, including a
16-frame ceiling witness. Ordinary quota, frame, memory, cancellation and
first-fault checks remain mandatory. The data-scale step reuses one test binary
and checks each exact name before running it; this is four selected cases, not
a new broad parameter matrix. Log filenames replace Rust's `::` separator so
the evidence can also be written on Windows.

Tier II archives revision/compiler identity, raw example, compiler and data scale
output, and independent oracle JSON records. Tier III stores the extra logs in separate
`probatio-candidate-*` artifacts; the existing Concordia artifact schema and
reducer remain unchanged. Existing candidate target directories are reused for
the extra example, compiler and data tests, preserving the collector's separate release builds.
These extra logs are supporting workflow evidence, not a new cryptographic
attestation or a release-qualification receipt. Archive all relevant artifacts
for the same candidate, run and attempt.

The programme's admission policy now requires an assertion replacement map,
separate static and measured workload evidence and selected critical mutations
or fault injection. It does not invent unmeasured time or memory reductions.

## Validation

At the initial tranche, all workflow YAML parsed successfully and all embedded
shell blocks passed `bash -n`. A structured comparison confirmed that every
original Tier I step remained unchanged before integration of PR #350. The exact
corpus function and both zero-match guards were
checked against the source. The existing 17 `test_concordia_v.py` tests passed;
`git diff --check` passed. Full hosted schedules, runner platforms, artifact
retention and manual dispatch can only be exercised after the workflows are
registered on GitHub.

After integrating PR #350's benchmark rationalisation, the extended workflow
and current policy commands use the moved oracle/harness paths. YAML and shell
syntax were rechecked, and both moved oracle CLIs still expose `--cases` and
`--report` (`--exchange` remains available for relational checks). Historical
baseline and measurement records retain the paths they actually executed.

The second tranche adds the retained independent-definition scale case to both
workflows with its own exact-name guard and log/listing artifacts. Tier II reuses
the release dependency cache; Tier III reuses the candidate's compiler-test
cache. Hosted timing is not used to replace this scale acceptance check or any
controlled performance gate.

The four data scale tests use the same guarded execution and artifact policy on
the schedule, relevant PRs, manual runs and all candidate platforms. Their
large-input acceptance criteria are preserved separately from the fast laws.

The Concordia probe-path audit confirms that PR #350 deliberately retains its
`benchmarks/nucleus_ii/` inputs and `benchmarks/transitus/closed-root.flx`; these
are valid tracked fixtures, not stale references. A new actual-checkout test
checks that every configured collector input remains a regular tracked file,
covering the migration gap that synthetic receipts cannot detect. All 18
Concordia tooling tests pass after this addition.

## PR CI build consolidation

See [CI optimisation](ci-optimisation.md) for the measured hosted baseline,
parallel gate graph, dependency-cache policy and post-change run evidence.
Default and backend-audit configurations remain separately checked, and all
six ignored qualification cases now run on every PR. Concordia's fresh,
immutable candidate builds and receipt policy remain authoritative for releases.
