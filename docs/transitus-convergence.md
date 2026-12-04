# Joined 0.98 verification candidate

This local convergence checkpoint uses the common base
`80b2439539091f4a196324a43df870fb51d79dff`. It is not a release, merge
authorization, or switch to the VM by default. It was rebuilt from the
published objects, not restored as the earlier local `b3347a9` candidate.

## Source inputs

| Input | Exact published head | Role |
| --- | --- | --- |
| #257 | `782c0296fb0c9eb22ee3aadb6828263422b7edec` | Existing audited mixed execution, bounded roots, structural and guarded host routes |
| #278 | `12f31210469a7af4888420afb9d2b160c2555cdf` | Census, Constructio and closed Optional evidence |
| #274 | `9bf602ca1278992111853bf8cdf6e57c9675c27f` | Same-owner scalar call return handoffs |
| #284 | `adf92b4e04ef39e8b430c2432f99b925dd502bb7` | Actio reference cursor yields and accepts ordinary leaves |
| #285 | `71ff9cc66990bf319327e734cf4804409df96022` | Continuatio tracked seeded prefix; no VM scan site |
| #286 | `d08784536df3d9f5e021b769518b016171559ae6` | Independently checked exact return-register type |
| #287 | `f0ee5d4e170c6ba888f959c97750fcfb2e549faa` | Non-certifying per-case ownership tool |

Optional inspection and regression follow-up, based on
`818f74e4e0169071227b029d9979ed59dceea47d`:

| Input | Exact published head | Role |
| --- | --- | --- |
| #271 | `de8c57037ed35e262d7761d83e0984226af65f05` | Independently checked plan metadata; never interpreted at startup |
| #272 | `c9e311fa009add1cfa78acd9b1ca3ce629d1c524` | Existing VM selected match-arm and untaken-work regression tests |
| #280 | `7f0d1427914ca31180038f76133ba61df48232f7` | Existing VM selected recovery-arm and reference failure/force provenance tests |

The #278 ancestry includes #266 Census
(`b03ca8f855a044a67e3a3fd201a0a39944cd924b`) and #276 Constructio
(`4b75012c7b6de4db8b4a8bd5546ac800843412d4`). The separately reviewed
census-only patch from `1bb33b925a5ae077dfd12b73c104819901e06ff3` admits
the exact Continuatio generic headers and bounded VM Scratch declaration;
it adds no execution.

Independent Ferrum #262/#275/#279, Alveus and Pondus drafts,
and other drafts not named above are outside this checkpoint; the
included builds and witnesses do not verify those combinations.

## Integration boundaries

- Ordinary verified scalar call continuations and closed root/nested
  block-return leases remain disjoint. Both the lowerer and independent
  verifier decline ordinary handoffs in a closed action image; the VM
  also rejects a cross-protocol handoff rather than consuming the wrong
  return lease.
- Actio's `ActionStep` belongs to the native reference cursor. Continuatio's
  shared seeded scan storage does not install a VM scan driver. Admissio
  checks the exact return-register type, not broad pending shape returns.
- The audit still emits exact #257 schema-2 keys. Closed Optional evidence
  is verified in its independent admission tests and real execution metric,
  not represented as a new sidecar path. The census classifies named
  boundaries, while the per-case gate separately checks actual dynamic
  dispatch for its limited matrix.

## Reproduction

Build using locked Rust 1.85, `backend-audit`, a dedicated target directory
and one job. Run the feature-enabled library, data and tooling suites,
strict all-target Clippy, the census and its negative drift tests. Use the
resulting audited CLI and its exact digest with the
[per-case gate](../benchmarks/qualification/TRANSITUS-OWNERSHIP.md). Run Transitus preview
only as non-certifying calibration; the strict cutover still requires
a separate receipt and independently verified ownership across all
executing ingress and continuation paths.

No default input route, unsupported fallback policy, or cutover receipt
was changed by this integration.
