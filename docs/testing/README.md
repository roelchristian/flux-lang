# Probatio VI — Purificatio

Review baseline: `b174e44e76b60b4f2216bdaf46ddd76be99978f7` (4 December 2026).
The checked HIR evaluator remains the production backend. This implementation
starts the consolidation programme; it does not certify Flux 1.0 or VM cutover.

| Deliverable | Implemented work and assertion mapping |
| --- | --- |
| P.VI.01 Census | [Reproducible source inventory and command measurements](census.md), including the immutable [baseline](baseline-b174e44.json). |
| P.VI.02 Purgatio | [Exact duplicate fixture and arbitrary documentary minima removal](purgatio.md). |
| P.VI.03 Instrumentum | [In-process source fixtures and representative interface parity](instrumentum.md). File-backed fixtures, resource matrices and explicit qualification policies remain covered. |
| P.VI.04 Lingua | [One text family, shared formatter round trips and verified semantic duplication removal](lingua.md). |
| P.VI.05 Algebra | [One statistics family, representation laws and retained numerical/resource witnesses](algebra.md). |
| P.VI.06 Actio | [One action-context family, retaining ordering, replay and failure boundaries](action-contexts.md). |
| P.VI.07 Compilator | [Compact registry inventory derived from executable builtin witnesses](compilator.md), with pure witnesses executed in process. |
| P.VI.08 Exempla | [One ordinary execution per example, representative matrix and exhaustive qualification](exempla.md). |
| P.VI.09 Machina | Deferred retirement: the VM cutover requirements remain unresolved. No HIR/image verification, backend-audit, strict ownership, allocation or transition-instruction witnesses are retired. |
| P.VI.10 Disciplina | [Admission policy and CI tiers](disciplina.md), with permanent rules in [TESTING.md](../../TESTING.md). |

P.VI.04–07 are bounded consolidations, rather than an assertion-level review of
every historical module. Callable/comprehension/aggregation families, the rest
of the numerical and array suites, and the relocation of remaining runtime
assertions from CLI/compiler tests still need that review. Their assertions
must be mapped before removal. The proposed 100–130-file and 1.4–1.7 MB targets
are not acceptance claims for this tranche.

See [selected mutation evidence](mutations.md) for a directed check of the
retained statistics law. This evidence is not a suite-wide mutation score.
The [initial measured results](measurements.md) record the achieved reductions,
unchanged costs and remaining measurement gaps.
The [second tranche](second-tranche.md) removes repeated runtime compilation and
execution, introduces faster laws with enforced scale qualification, and records
its separate measurements and mutation evidence.
Compilation, execution and process-count measurements are recorded separately
from static source counts; tracing overhead and cache state must accompany any
comparison. Hosted CI and cross-platform release evidence must still be
collected by the workflows on an integrated candidate.

The second tranche keeps type admission's 2,048-independent-definition fixture
as explicit scale qualification in every-PR/weekly Tier II validation and each
Tier III candidate platform. A fast aggregate-over-limit semantic law remains
in Tier I alongside forged-HIR and illegal-expansion rejections. The scale
acceptance criterion is retained; its invocation and evidence live in the
[CI tier policy](disciplina.md).

The same tiers retain four original large tail/callback witnesses: 100,000-step
curried fold and mutual-tail execution, plus both 120,000-step callback
frame/work/memory cases. Tier I keeps the bounded exact-work and resource laws;
the large-input acceptance criteria and their exact assertions remain scheduled
and required for each candidate platform.

The [CI optimisation pass](ci-optimisation.md) addresses repeated release builds,
serial configuration checks and dependency caching, with hosted timing evidence.
