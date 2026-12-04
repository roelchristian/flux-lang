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
| All steps in `ci.yml` at `b174e44` | Unchanged commands in Tier I; census tooling unit checks added |
| Complete examples execution matrix | Exact ignored corpus test, weekly/manual/high-risk Tier II and every Tier III Concordia platform job |
| Numerical equivalence smoke (`--cases 2`) | Retained in Tier I; 32 generated sets additionally run in Tier II |
| Algebra, spectrum and exact residual oracles | Retained in Tier I |
| Relational/interchange smoke (`--cases 2 --exchange`) | Retained in Tier I; 32 generated sets plus interchange additionally run in Tier II |
| Backend audit, Transitus fail-closed checks, Mensura calibration and quotas | Retained in Tier I |
| Concordia candidate collection/reconciliation | Retained; additional examples failure contributes to actual platform matrix failure |
| Controlled release performance and VM closure acceptance | Still required separately; no hosted runner timing or same-build calibration is substituted |

The extended workflow uses PR path filters for production source, Cargo inputs,
shared fixture and example harnesses, examples and relevant oracle dependencies.
Its schedule keeps the complete corpus matrix active even without matching PRs.
Both added execution sites first list and verify the exact ignored test name,
so an older candidate with zero matching tests cannot silently pass.

Tier II archives revision/compiler identity, raw example output and independent
oracle JSON records. Tier III stores the extra example logs in separate
`probatio-candidate-*` artifacts; the existing Concordia artifact schema and
reducer remain unchanged. Existing candidate target directories are reused for
the extra example test, preserving the collector's separate release builds.
These extra logs are supporting workflow evidence, not a new cryptographic
attestation or a release-qualification receipt. Archive all relevant artifacts
for the same candidate, run and attempt.

The programme's admission policy now requires an assertion replacement map,
separate static and measured workload evidence and selected critical mutations
or fault injection. It does not invent unmeasured time or memory reductions.

## Validation

All workflow YAML parsed successfully and all embedded shell blocks passed
`bash -n`. A structured comparison confirmed that every original Tier I step
remains unchanged. The exact corpus function and both zero-match guards were
checked against the source. The existing 17 `test_concordia_v.py` tests passed;
`git diff --check` passed. Full hosted schedules, runner platforms, artifact
retention and manual dispatch can only be exercised after the workflows are
registered on GitHub.
