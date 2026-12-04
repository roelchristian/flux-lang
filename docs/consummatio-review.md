# Consummatio independent qualification review

Verdict: **NO-GO**. This report is a development review, not a release
receipt. It does not authorize T.13 or T.14. The qualification agent did
not author the runtime, semantic generator, performance collector or
acceptance reducer reviewed here.

## Baseline and scope

The baseline checkout was clean at
`b174e44e76b60b4f2216bdaf46ddd76be99978f7`. The
historical reference oracle remains
`a507ce80dda58cb3b24b459bd1ca180fdb25e5f6`, as specified by
[`TRANSITUS.md`](../benchmarks/qualification/TRANSITUS.md).
Historical T.C.01 timings are not observations of the modified candidate.
No controlled performance qualification was run for this development
review.

The existing execution inventory passed its drift checker:

```text
python3 -B tools/transitus_census.py
956 declared constructs; mixed=218, native-owned=116, unsupported=547, vm-owned=75
```

These are scoped inventory declarations, not 547 distinct runtime defects
or a readiness score. The presence of mixed and unsupported execution
declarations prevents using inventory success as production closure.

## Blocking observations

| Requirement | Exact observation or reproduction | Measurable closure |
| --- | --- | --- |
| D-B02 / T.D.02 general executable lowering | `src/compiler/hir/executable/lower.rs` still uses guarded cohort arms and declines valid compositions; its remaining HIR gaps are now exhaustively enumerated. `verify.rs` rejects unsupported expressions. The inventory preserves the declared gaps. | Every executable `ExprKind`, supported value/evidence representation and native invocation edge has a reviewed generic VM route; declining a specialization preserves execution through that route. |
| D-B03 / T.D.03 VM invocation and continuations | The inventory's `vm-calls`, `stream-owned`, `query-owned`, `traversal-owned`, `actio-context`, `shape-return` and `action` policies explicitly constrain the accepted call/continuation compositions. | General captured/dynamic callables and deferred callbacks use VM frames/continuations; all four historically incomplete whole-workload families pass strict ownership under both policies. |
| D-B04 / T.D.04 workload closure | The archived phase-2 engineering fixed corpus still refuses evidence, ordered effects, finalization and reconciliation under both policies. Its separate 19-workload inventory also refuses deferred ordering. Earlier generated startup and stream refusals below were remediated, not accepted as exceptions. Current-source remediation requires new artifact-bound evidence. | All existing whole workloads and strict probes pass both policies with the required positive ownership witnesses and no legacy/refusal/unsupported counters. |
| D-B05 / T.D.05 evaluator isolation | The new `vm-only-qualification` feature excludes recursive expression/action dispatch bodies and rejects HIR/Preview at ingress. Narrow owned probes pass; supported-corpus execution without those bodies remains incomplete. | The isolation build passes the entire supported corpus; injected legacy entry is rejected before the attempted operation's authored work. |
| D-B06 / T.D.06 semantic/resource equivalence | Selected historical comparisons, controlled cancellation and failure-cutoff regressions pass; these do not cover all feature compositions or qualify the full resource/semantic contract. | Candidate-bound generated and mandatory corpus evidence has zero unresolved discrepancies in values/representations, ordered effects, failures/spans, logical charges, controlled cancellation and repeated force. |
| D-B07 / T.D.07 execution, latency and RSS | T.C.01's historical observations and T.C.02's historical control noise cannot qualify this candidate. | Every designated workload/policy meets its execution median, long p95 or short added-latency rule, plus physical RSS, on complete admissible measurements. |
| D-B09 / T.D.09 measurement integrity | No admissible controlled sessions have been established. All 48 pinned engineering A/A controls failed the frozen noise ceiling. | At least two fresh controlled sessions, pinned CPU, declared warmups/sample floors, stable host controls and all mirrored A/A gates within the frozen noise ceiling, bound to unchanged candidate artifacts. |
| D-B08 / T.D.08 runtime ingress | The new collector can explicitly select the candidate VM before T.13, but no complete accepted candidate-ingress receipt exists. The ordinary HIR default is expected until T.13. | Qualify CLI, checked alias, REPL, profile/phases and source/prepared/admitted embedding against the same explicit production candidate, then repeat with actual default in T.13. |
| D-B11 / T.D.02 descriptor-pool admission | Independent review reproduced valid nested matches rejected because per-image pools were bounded by unique HIR nodes. The fix uses emitted-code bounds with exact source and pool-consumption checks; its positive and malformed-pool regression passed independently. | Demonstrate both policies, exact results/work/failure order and strict ownership for repeated operations, while oversized, unused and forged entries remain rejected. |
| D-B12 / T.D.02 rigid record-type equivalence | Independent review reproduced reversed-label record construction and mapped input refusals. Exact source/slot checks now retain field order while comparing checked types by label; both archived release replays pass. | Preserve results, rendered order, work/cancellation and source provenance across direct, dynamic, partial, returned and mapped calls, with no arbitrary type-variable substitution. |
| D-B13 / T.D.09 runtime refusal evidence | The phase-2 executable can refuse a live unsupported stream plan after a VM-owned output prefix while reporting zero unsupported entries. Current source separates typed runtime and static ingress refusals; its exporter, validator and frontier regressions need integrated acceptance. | Reconcile integer static/runtime counters exactly to their total, reject static declines followed by image execution, preserve reliable runtime failures in observation mode, and reject any decline or missing proof in strict qualification. Resource and semantic faults must not manufacture unsupported-route events. |
| D-B01, D-B10 / T.D.01, T.D.10 independent integrated review | This working tree is not a clean committed release candidate; independent review cannot attest a collection of agent branches as one release. | One exact clean integrated commit, accepted contract/register hashes, immutable matched artifacts and receipts, all mandatory gates passing, and an independent unconditional review of that commit. |

The full supported language contract takes precedence over an incomplete
sample matrix. A newly reproduced semantic or safety defect remains a
blocker even if the generator or fixed workloads did not anticipate it.

## Independently reproduced development failure

In the initial development snapshot, after the audited debug executable
became available, the qualification agent independently generated 48
default-seed fixtures and ran `check`
on every fixture: all were valid, with no frontend diagnostics. A separate
bounded differential run used:

```sh
python3 -B tools/consummatio_semantics.py --binary target/debug/flux \
  --out /tmp/qualification-semantic-review --cases 8 --depth 3 --shrink-steps 0
```

The exit status was 1. Of 48 observations (8 programs × 2 policies ×
default/8/32 work cutoffs), 30 passed and 18 failed. The report explicitly
retained `release_qualification: false`. The captured debug binary SHA-256
was `16c48d60a1a2c10b1b3622d2bf766836b996a10adf19c5b5deb713f20c6de1d0`.
This observation is not a measurement or release receipt for the eventual
integrated commit.

The first failing row was `seed-130013-case-0000`, optimizer 0, default
work limit; fixture SHA-256
`6bf19f8d3e45b9a4bab0333b1c3915800db4257619ef195b1949cd90c751fafe`.
HIR completed successfully; VM returned
`R0001: VM backend cannot own an eager initializer in this program` before
printing `begin`. This discharges no blocker. It concretely reproduces the
coverage/ownership obligations D-B02 and D-B04; it is not classified
as an unexplained semantic discrepancy.

The captured summary and generated input remain at
`/tmp/qualification-semantic-review/summary.json` and its sibling `corpus`
directory. Reproduction requires a fresh output directory.

The full ordinary audited library suite also exposed an existing nested
action failure under pinned Rust 1.85 in this environment:

```sh
cargo +1.85.0 test --locked --features backend-audit --lib \
  plain_action_cohort_owns_nested_forces_and_action_valued_returns -- --nocapture
```

The error is `R0001: native callback or action stack safety limit exceeded`,
span 40..60, at `src/runtime/engine/scalar_vm/actio_tests.rs:38`. The
qualification agent independently reran the same compiled test in the
untouched baseline checkout `/tmp/consummatio-baseline`, verified its HEAD
was exactly `b174e44e76b60b4f2216bdaf46ddd76be99978f7` and its worktree was
clean, and reproduced the identical failure (exit 101). This demonstrates
an environment-reproduced baseline failure; it does not waive D-B03 or the
resource/semantic gates. Increasing a safety limit merely to make the test
pass would not establish correct continuation ownership.

The integration suite found the corresponding existing resource mismatch
in `actio_ii::nested_forces_preserve_first_logical_depth_and_work_faults`:
at depth 16 and work 2000, the VM returns 7 while HIR hits the same native
stack safety error at span 40..60. The qualification agent independently
reran the compiled data test in the clean baseline checkout and reproduced
that exact mismatch (exit 101). Reproduce with:

```sh
cargo +1.85.0 test --locked --features backend-audit --test data \
  nested_forces_preserve_first_logical_depth_and_work_faults -- --nocapture
```

Both failures were present in the initial development snapshot and clean
baseline, rather than introduced by conditional evaluator exclusion. That
initial ordinary full test run was not green. Its integration logs show compiler 198,
examples 24, language 583 and tooling 210 passed; data had 545 passed and
this one failed. The library run had 904 passed, one failed and one ignored.

### Follow-up remediation of the nested-action regressions

The subsequent runtime change preserves `core`'s original
validation/work/arity and text, packed, effects, collections, native and
JSON pre-dispatch order. Only after that unchanged preamble does it route
`Execute` through the existing force protocol. The large value-operation
match is in a separate non-inlined `core_value` helper, so its unrelated
temporaries no longer remain on the native stack during a nested force.
The effect-context check, composed-action unwrapping, source span and
cancellation path remain the same. The 384 KiB native bridge guard and
logical resource policy were not increased or weakened.

The qualification agent inspected the diff and independently reran the
two compiled regression tests against the changed implementation: both
passed. This resolves those exact baseline reproductions. It does not
close D-B03 or D-B06: general dynamic/native continuations and the full
semantic/resource corpus still need qualification. The extra native
wrapper on non-`Execute` operations also needs the broad callback/data
suite to rule out a different physical-headroom regression. As a targeted
check, the qualification agent independently ran `tail_execution` (15
tests) and `urgent_callback_frames` (10) against the changed data-test
artifact; all passed, including bounded synchronous frames, controlled
depth failures, nested captured environments and a 100,000-step fold.

## Review method

The qualification role inspects source and receipts independently and
reuses the existing gate's strict audit validation. New infrastructure is
reviewed for missing evidence, wrong candidate/artifact identity,
incomplete policy/workload matrices, duplicate or malformed receipt data,
and attempts to substitute a declaration for measured execution.

The existing Python gate regressions were independently run during this
review at their original pre-reorganization paths:
`benchmarks/transitus_test.py` (20 tests),
`benchmarks/transitus_routes_test.py` (9),
`benchmarks/transitus_closure_test.py` (10), and
`python3 -B -m unittest discover -s tools -p test_transitus_census.py`
(4). They passed. The three benchmark modules now live under
`benchmarks/qualification/`; these historical counts are not a validation
claim for the relocated source. These runs did not execute Flux or qualify its timing.

An exit-zero tooling test is evidence that the tooling test passed. It is
not evidence that the production VM meets any release gate unless the
underlying execution, build and independent review receipts also exist.
T.13 and T.14 remain separate actions after qualification.

## Review of the implemented safeguards

The independent review found four gaps during implementation and checked
their remediation:

- Per-session host settings must agree with the run baseline, as well as
  each other. Otherwise one entire session can run with altered settings
  and recover before the final global snapshot. The collector and archived
  raw validator now reject this case, with a dedicated negative test.
- The injected legacy-bridge test's positive HIR control cannot execute
  in a VM-only artifact. It now uses Default/VM controls for that feature,
  retaining HIR/VM controls in ordinary builds, and still tests the actual
  injected call, exact refusal trace and absence of the attempted effect.
- Candidate evidence must be collectable before the default switch and
  independent acceptance, without requiring a false closure assertion.
  The existing runner now has `--qualify-candidate`: it selects strict
  explicit VM on candidate CLI/REPL/profile/phases and the separately
  compiled candidate embedding client, keeps the historical oracle
  unchanged, and always retains a non-certifying NO-GO. The actual-default
  `--cutover` run remains after T.13 and requires accepted D evidence.
- CLI/probe binaries and review inputs must not change during execution.
  The runner now rehashes all four binaries, its own source and applicable
  build/D review receipts before issuing the verdict. Candidate, probe,
  build-receipt and runner mutations are covered by negative tests and
  invalidate candidate evidence. The raw performance collector and D
  archive validator also check their supplied artifact identities.

The qualification agent independently reran all four compiled
`vm_only_qualification` tooling tests and the real
`transitus_b14_injected_reference_bridge` unit test in the isolation
artifact: all five passed. The recursive evaluator bodies' conditional
compilation was inspected directly; debug-symbol comparison supplied a
supplemental check that ordinary evaluator helpers are absent from the
isolation executable. This establishes the narrow boundary mechanism,
not supported-language execution closure.

The existing runner's 23 tests, new Consummatio reducer's 10 adversarial
tests, semantic tool's 23 tests and final performance tool's 51 tests
passed independently. The performance validator rejects missing candidate
Git objects and false ancestry. Its full archived matrix validator reuses
the fixed corpus
(19 cases × both policies), recomputes clocks and noise from raw pairs,
and rejects candidate, fixture, policy, host-control and audit drift.
Synthetic passing fixtures test the validator; they are never release
evidence.

The reducer distinguishes accepted external review evidence from actual
production cutover. `evidence_accepted: true` alone leaves
`cutover_eligible: false`. External source, semantic, resource and ingress
attestations require named findings/reproductions and archived raw
support, but identity strings cannot authenticate a reviewer or prove
that logs were honestly collected. The historical executable gate remains
necessary. The typed generator always reports its unqualified dimensions
and cannot close the entire semantic gate by itself.

## Follow-up architecture and evidence review

The subsequent [execution remediation](consummatio-remediation.md) removes
startup's duplicate construct whitelist and permits ordinary verified
instructions there. The independent verifier still checks source operands,
binding order, types and returns. The shared native leaf certificate
requires runtime availability, exact arity and closed types, purity **and**
an explicit NoCallbacks execution contract. Application/default protocols,
source-sensitive constructor rewrites and authored callback kernels do not
become leaves by being pure. Inert action transport captures source and
environment without forcing it; actual force still enters a verified
source body or the owned context/host-leaf machinery.

The new dynamic user-call route resolves the live same-admission descriptor
to a verified body in a complete action image and reuses the existing
partial application, frame, shape and ordered-return machinery. Coverage
is independently reconstructed from named, scoped, anonymous and suspended
source bodies. The existing lexical evidence lane still forbids reifying
its enrolled named functions; dynamic calls cannot bypass their direct
witness checks. Core/ordered-wrapper callbacks and unresolved generic
domains remain explicit gaps. Generic force retains exact optional factory
certificates, otherwise checks the live source block against the complete
action map. Its dynamic-force marker is independently rederived, and the
legacy Preview selector recognizes the broader route.

At the pre-map checkpoint, the qualification agent independently reran 13
targeted tests: four exact-image/retention/partial/capacity checks; the
nested-pool regression; dynamic calls and foreign descriptor/signature
checks; dynamic-force completeness/forgery checks; native leaf provenance
and unowned-producer checks; same-typed import/read/foreign-admission
mutations; actual shaped-call failures; and valid uncontracted-callback
semantics. All passed. Old admission-count assertions were updated only
where valid programs acquired a general route; malformed-source, slot,
epoch, descriptor and shape assertions remain active. The broader library
checkpoint was 917 passed and one ignored. This checkpoint does not
establish general native callback closure.

The qualification agent discovered D-B11 using valid three- and four-level
Boolean matches: HIR printed `1`, while VM reported an invalid executable
image. The clean baseline reproduced it. Full bodies and independently
owned arm entries legitimately repeat constants and call sites, so HIR
arena length was an invalid table bound. The new bound is emitted code
length, already subject to MAX_CODE, and every table entry remains consumed
by an independently source-checked instruction. The dedicated test covers
depths 1–5 and verifies rejection of unused and oversized constants/sites;
it passed independently. The new named blocker remains open pending its
full closure evidence and integrated qualification.

Historical-oracle support was also inspected and its 30 protocol tests
passed independently. The old binary receives no modern backend/audit
arguments, independently admits the selected subset, and retains exact
status/output/failure/profile comparisons. Both old artifact and receipt
are rehashed; source drift or unsupported historical input remains
unqualified. These checks verify declared build evidence, not authenticated
provenance.

For the lowering remediation, the qualification agent checked all 13 hashes
in `/tmp/consummatio-performance-engineering/engineering-index.json` and
confirmed the source manifests differ only in the lowerer. The pinned
engineering control archive contains 48 mirrored A/A controls: all failed
the 3% ceiling, with noise floors from 32.35% to 592.96%. The direct body
emission reduction and exact image equality are established; no overall
latency improvement or performance gate is accepted from those timings.

### General sequence mapping and deferred construction

The strict-sequence Map cursor reuses ordinary VM callbacks. Operand
evaluation, including a callback-producing factory, completes before the
operation starts. Its single canonical operation charge precedes the full
output reservation, which uses the same `ValueBuilder::try_slots` as the
reference collector. Empty input does not prepare or invoke the resulting
callable. Immediate native results and partial applications advance the
cursor in a loop; authored bodies enter the same machine through verified
descriptor identity and body ownership. Shape-return checks run at the
callback return depth before accepting its value into the cursor. This
path does not call the recursive `finish_application` dispatcher.

Independent execution of the compiled generic Map cancellation test passed
at every controlled poll for structural values, returned suspensions,
callback-factory failure, native/partial callable forms and shape failure.
The polymorphic whole-workload cancellation test initially refused entry;
after the template/return remediation it passed independently at every
controlled poll. This is evidence about ordinary strict sequences,
not closure of every native callback or deferred terminal protocol.

Deferred stream/query construction has an explicit `DeferredConstruction`
contract and a separate construction counter. It retains checked values
and callbacks without running them. Materialization, fold and profiling
terminals remain outside that classification. Independent review found
and checked two corrections: source operation evidence resolves aliases
through the registry to the exact operation, and ownership classification
recognizes the constructor family before legacy operation-based leaf
rules. Twelve deferred-related tests passed independently, including
forged source/operation/family/window rejection, inert transport, exact
work cutoffs and prior stream/query ownership regressions. A constructor
receipt supplies no ownership evidence for subsequent demand. The separate
no-HIR build also passed the retained divide-by-zero-callback constructor
test under both policies without invoking those callbacks.

The cold scalar-image preflight was also reviewed against `declare_all`:
it rejects only eager global types that the unchanged full-scalar type
admitter would reject before any body. Other image selection paths remain
available. Its exact image/decline equality regression passed independently.

### Polymorphic calls and the remaining lexical evidence frontier

The source verifier rederives each supported function template and its
quantified variables, including nested carrier types. Repeated variables
must bind consistently. Runtime dynamic calls check both the live
descriptor's residual declaration and any instance, so replacing a
descriptor's instance cannot disguise a different monomorphic signature.
Closed-record equivalence matches labels while retaining authored value
field order; it does not bind unrelated type variables.

Before application can recycle a caller frame, the VM captures the checked
return instance and frame-free proof. That transient instance is bound to
the caller function, call PC and callee, then consumed on entry. Partial and
immediate-result paths do not create one; non-generic entry clears it.
Independent review found a final staged-tuple handoff that lacked this
preparation, and the remediation moves proof capture before application.
Generic returned closures, actions and aggregates use their resolved
lexical types for reclamation; an unresolved type variable does not imply
that its runtime value is frame-free.

Twenty generic-related compiled tests passed independently at the next
checkpoint, including scope/slot/template and descriptor forgeries,
reordered records across four call forms, captured returns, source action
forcing and the staged-tuple lifetime/work regression. A separate public
API harness also confirmed both policies for true immediate partial-user
Map callbacks and escaping closures mapped through generic identity.

This does not cover inherited evidence absent from a closure's own
signature. The same harness independently reproduced this valid source:

```flux
factory(x:~a):z -> z := \y -> @ (\unused -> y) x
!^ =>
    ! print (@ (factory 7z) 5z)
```

HIR prints `5`; the reviewed development VM refuses entry under both
policies. The outer lambda has a closed `z -> z` signature but its body
uses captured `x:~a`. Its needed lexical evidence cannot be derived from
that signature alone. Source-derived inherited evidence remains an
explicit D-B02/D-B03 obligation. Collecting arbitrary variable numbers
from body nodes would not establish their lexical authority.

The review also exposed label-equivalent record construction and Map
admission gaps. Their remediation retains exact source types and record
rendering order while using rigid label equivalence for checked
boundaries. The qualification agent independently confirmed both exact
reproductions pass in the archived release-profile engineering binary
below; this does not justify arbitrary type substitutions.
Native constructor callbacks such as mapping `&print`
remain separate from callback-free numeric leaves where nominal action
results require their own checked construction contract.

The subsequently checked inventory has 967 scoped declarations
(`mixed=225`, `native-owned=118`, `unsupported=548`, `vm-owned=76`). Its
drift check passes. New constructor, Map and generic proof declarations
explain the changed inventory surface; these counts are not a release
readiness score.

### Integrated engineering checkpoint

The immutable release-profile engineering executable at
`/tmp/consummatio-integrated-release-current/flux` has SHA-256
`548df65558345ec939d1e124b1e268f11edc87cd9ab772a2eef7706c076b01ad`.
Its build uses locked Rust 1.85.0 with `backend-audit`; its archived source
index is
`f24a42424c0c0b2f8311d3ed76a222ed3bd569f6ed328775eac6e739626a499f`.
The qualification agent independently verified all six artifact hashes in
its `engineering-build.json`. The build explicitly says
`release_qualified: false`: its source is a dirty engineering snapshot.

Independent frontend/HIR/strict-VM replay of five exact programs under both
policies is retained in
`/tmp/qualification-integrated-release/review.json`, with sources, commands,
raw output/errors and audits. Record construction preserving reversed field
order, mapping reversed-field records, and true immediate partial-user Map
callbacks pass. The existing strict audit validator confirmed positive VM
instructions, complete empty reference traces and zero legacy/refusal
counters for all six successful observations. The inherited-evidence
closure and native `&print` Map reproductions still fail before effects,
with `backend: none`, one unsupported entry and zero VM/HIR/reference
execution. Binary hashes agreed before and after the replay.

The broad audited regression checkpoint subsequently passed 2,528 tests
with one ignored, including library, binary, compiler, data, examples,
language, tooling and doctest targets. Default and audited strict all-target
Clippy passed. These are regression results, not a release receipt. Further
runtime changes to aliases, inherited scope, ordinary callable closure,
sorting and deferred demand require new artifact-bound evidence.

The archived fixed-corpus collector contains 56 observations: 20 satisfy
its current checks, 10 actually refuse VM ownership and 26 match the fixed
golden behavior but lack required positive witnesses. Its rows retain
candidate audits and golden outcomes, rather than independent HIR raw
observations. Missing witnesses remain unqualified evidence; they are not
unexplained semantic differences, and cannot be silently removed from the
frozen acceptance contract. Any exported witness must describe an actual
corresponding executed event across the generic and specialized routes.

The stable detached three-arm generator capture for that same executable
completed with 288 passing observations: 48 sources, both policies and
ordinary/8/32 work limits. Same-revision HIR, strict VM and the independently
built historical oracle agree for the admitted subset. The historical
binary SHA-256 is
`e53b9b0f824caeb8780690d98d3e872dd0a60f4795d2c7fb2241e58be87c5722`.
The report at `/tmp/consummatio-final-generated-frozen/summary.json` records
no source, candidate or historical artifact change and a supported-subset
pass, while retaining `release_qualification: false` and its explicit
unqualified dimensions.

The separate 19-workload inventory passes 32 of 38 policy observations;
streams, reconciliation and deferred ordering remain refused under both
policies. The matched public embedding client completes with five clean
VM audit records per policy and a successful historical control. The
qualification agent inspected these archive summaries and their exact
candidate identity. They describe the archived engineering snapshot,
not the subsequently edited runtime or an accepted release candidate.

### Second integrated engineering checkpoint

The later immutable executable `/tmp/consummatio-phase2-release/flux` has
SHA-256 `dbacc6c92ac6278a34d0a444fdcc528478d8d96afa07923fcd7943200b936f04`.
The qualification agent verified all six archived build artifact hashes;
the source index is
`68da8b8ec4ec040c99ee1bba3aa40a6283466963270c7b95aa14d015ea46a8b8`.
The manifest explicitly records that workspace source advanced after the
immutable copy. This is release-profile engineering evidence for that copy,
with no timing or release qualification.

Independent replay of all five earlier review programs at both policies now
passes, including the formerly refused inherited-evidence closure and
native `&print` Map program. Status, raw stdout and diagnostics match
explicit HIR; official strict audit validation proves positive VM execution
and complete empty reference traces. Hashes agree before and after the
replay, archived at `/tmp/qualification-phase2-release/review.json`.

The separately collected phase-2 generator again passes all 288 three-arm
observations and historical subset comparisons, without source or binary
drift. Its mandatory workload inventory passes 34 of 38 observations:
reconciliation and deferred ordering remain refused under both policies.
Its fixed corpus has 34 passing rows, 14 missing positive witnesses and
eight actual ownership refusals. The public embedding client again has
five clean VM execution records per policy and a successful historical
control. No weighted readiness conclusion follows from these counts.

Independent compiled regressions also pass for ordinary complete callable
coverage/startup (4), inherited evidence (5), native callable contracts and
grant/transport/prefix tests (8), stable sorting (3 tooling tests), stream
regressions (51) and the structural no-HIR generic linear-stream probe.
Each is a check of its named artifact; subsequent changes are not certified
by those executions.

Source review of inherited evidence checked the distinction between fresh
quantifiers and captured variables even when both occur in a signature,
explicit binders reusing a numeric ID, exact source-layout ownership and
the actual retained parent chain. Native constructor review checked exact
standard error identity, inert construction without grants, current grants
at forcing, and identity-preserving retrieval separate from arithmetic.
Ordinary complete-callable coverage grants invocation, while startup
publication and action forcing retain their separate proofs.

Two limitations remain explicit for that phase-2 snapshot. Unsupported
native stream graph/Unfold/Iterate protocols can refuse after earlier
authored effects, and only successful whole-plan preflight earns an owned
terminal counter. Also, inherited callback environment validation then
occurred at demanded invocation rather than the shared undemanded-stage
preflight. The current-source repair and its negative test require a new
artifact-bound check. Zero static `unsupported_entries` alone cannot
establish that runtime native protocols never declined execution.

### Third-tranche independent source and regression review

The qualification agent copied the later audited library-test executable
before running its focused suites. Its SHA-256 is
`bf2a6f1329b81709bd0980674a1fd36b601aec820c2ff6e9172dd8903aaeb7a4`.
The following filters pass independently: sequence bind (7), contextual
Map (4), constructor-headed Map (7), general equijoin (8) and generic query
ordering (4). Commands, logs and hashes are retained in
`/tmp/qualification-phase3-review/tests.json`. This is a check of that
compiled test artifact, without an assertion that later source edits or
all production build inputs match it.

Passing a finite workload matrix still cannot establish total executable
lowering. A separate independent boundary probe of immutable phase-2
`dbacc6c9` confirms that a 32-field structural record executes under HIR
and strict VM, while a valid 33-field record and a valid 129-byte field
label succeed under HIR but are refused before VM startup. Both optimizer
policies reproduce these results. Exact sources, commands, raw output and
audit records are in `/tmp/qualification-type-boundaries/summary.json`.
That snapshot bounds structural type width at 32, labels at 128 bytes,
type nesting at 12 and type nodes at 256. Later remediation under review
replaces those independent eligibility bounds with the existing compiler
type-tree authority, retaining source-count and projection identity proofs.
Its final compiled replay is still required. A separate valid 70-argument
function prints 69 under HIR but is refused by that VM artifact at both
policies, corresponding to the remaining 64-formal signature limit; the
reproduction is in `/tmp/qualification-call-arity/summary.json`. These are
concrete D-B02 obligations outside the passing sample matrix; the frozen
language contract does not turn them into eligibility exceptions.

Later independent source review confirms that the closed-data remediation
uses the compiler's unchanged 16,384-node and depth-128 authority, including
implicit constructor heads and fixed arguments. Full callable declarations
are checked before signature/scope walks; individually legal arguments do
not bypass the aggregate signature budget. Compact projection offset 255
means absent hint and retains authored-name lookup, while the independent
verifier rederives the exact hint and tuple count. The former 64-formal
admission restriction is replaced with checked operand/register encoding
within the same compiler type authority, preserving the shared runtime
evidence guards.

Independent artifact
`fe6db3c5335127272269aaee18e9a75c8e43915024550fcbd5d9cb7c2dae7f17`
passes 18 closed-data tests, one shared-authority parity test, seven host
leaf tests and three host constructor certificate tests. These include
300-field/reordered data, long labels, depth-100 values, 70-formal
full/forwarded/reused-partial calls, work/cancellation boundaries and
malformed counts, windows, hints and source ownership. Logs and hashes
are in `/tmp/qualification-phase3-review/later-tests.json`.

An additional independent aggregate-capacity probe still demonstrates
D-B02 on the earlier CLI artifact: 1,000 distinct one-field record globals
run through HIR and VM, whereas 1,025 valid globals print 1024 under HIR
and are refused at VM startup under both policies. This corresponds to
the separate 1,024-entry whole-type pool limit, not the per-type compiler
budget. The small source and exact observations are retained in
`/tmp/qualification-type-pool/summary.json`. This remaining reproduction
must not be hidden by the successful field-width or arity remediation.

Additional concrete language-contract frontiers were independently replayed
under both policies against `d3ffa4dc`: an open-row projection function
prints 7 through HIR, a `num`-constrained generic doubling function prints
14, and mapping an authored increment callback over a dense array prints
`array [2] [2 3]`. Each valid program is refused at VM root admission.
Sources and raw results are in
`/tmp/qualification-remaining-contract/summary.json`. These remain separate
row/class-evidence and eager array-callback obligations; ordinary closed
polymorphism and sequence mapping cannot certify them. The same distinction
applies to supported Action/nominal constructor methods, unsupported
native deferred protocols and finalization's error-mapping callbacks. New
source edits require a final artifact-bound replay before these observations
can be updated.

Constructor-headed Map keeps representation, signature fitting and method
authority separate. The verifier rederives each constraint's class, head
and lexical owner from checked source. Own and inherited grants remain
distinct even when a captured head occurs in a callable signature. At
activation, the runtime searches the actual retained parent chain for the
exact source layout, proves that frame owns the head, compares captured
and prepared constructor instances, and requires the supported lexical
native Map method. This review found no concrete bypass of that authority.
The negative regressions exercise foreign source owners, wrong heads or
classes, forged instances and fixed Result error types, rather than only
successful containers. Contextual Map also preserves the original typed
Failure identity and payload.

Independent review found another D-B12 occurrence in the new generic query
sort preflight: a valid selector annotated with reversed record labels was
rejected after printing `before`. A reduced input is retained at
`/tmp/qualification-query-record-order-min.flx`. The correction compares
logical row and callback types rigidly by label while preserving actual
table layout. Reshape and Window can retain actual field order different
from a declared row annotation; the ordering continuation therefore binds
the actual materialized input schema separately and checks its actual
output against that schema. Exact source-plan links, move-only cursor
custody and parent ownership checks remain. The independent query suite
passes reversed selector and barrier annotations, polymorphic draining,
every work/cancellation boundary, 6,000 rows and repeated materialization,
plus foreign owner/schema/stack and unsupported-protocol negatives.

The shared equijoin cursor retains RHS-first key callbacks, including when
the LHS is empty; Right Join retains RHS-major output. Output admission
for a left row precedes the next left callback. Canonical key allowance is
captured before row reification and callback work, and the returned key
value drops before its canonical key reservation. Paired indexes, matched
flags and buffered keys release before materialization; membership indexes
remain live through gather. The VM uses the shared native callback
scheduler and explicitly tracks a lazy retained cursor without increasing
the historical native-return envelope charge. Since HIR now drives that
same cursor, same-revision HIR/VM agreement alone is insufficient: pinned
historical or immutable pre-change HIR observations remain necessary.

A tight-memory join probe observed first successful tracked-memory limits
of 7,936 bytes for HIR and 11,520 for VM with optimization off, and 7,616
and 11,264 with optimization on. These are real storage-overhead increases,
not accepted physical parity. These observations precede the additional
retained-witness payload accounting described below. The existing contract distinguishes logical
work and wire-byte charges from physical allocation cutoffs
([`TRANSITUS.md`](../benchmarks/qualification/TRANSITUS.md), resource qualification), so a
truthful additional live cursor/frame reservation can change which backend
fits a tight `max_memory` cap. This does not excuse arbitrary domain errors
or changed logical failure precedence. Closure still requires exact
values, errors/spans, effects and logical charges with sufficient storage,
all work/element/cancellation boundaries, attribution of changed physical
cutoffs to actual reservations and their release order, and independent
pre-change HIR comparisons. Resource and physical RSS gates remain open.

Subsequent source review found that the new cursor's inline reservation
excluded the heap payload of four owned checked-type trees retained across
asynchronous callbacks. The implementation now adds their existing checked
`type_heap_bytes` calculation to the lazy cursor reservation, with overflow
rejection and the same lifetime and key-allowance snapshot point. This
addresses the source accounting concern. Synchronous per-request type
clones were preexisting temporary dispatcher metadata. The review does not
describe a header-only reservation as accounting for retained payload.

An independently copied post-correction debug executable has SHA-256
`d3ffa4dcd071aafc7dbb569ad092c461a52bcbdc402b1dc6c9774e81169ed4fd`.
The qualification agent replayed 54 observations across the pinned
historical oracle, immutable pre-join HIR, current explicit HIR and strict
VM. All four arms agree in raw status, output and diagnostics, including
the six join modes, duplicate order, empty-side key failures, callback
factory faults and output-limit cutoffs. All 54 VM records independently
pass the official strict audit validator with complete empty reference
traces. Sources, commands, hashes and records are retained in
`/tmp/qualification-join-oracle/summary.json`.

Independent raw revalidation of the implementation agent's wider archive
also confirms all four binary-copy hashes and 18 source/policy bindings.
There are 2,688 work-cutoff rows with zero current-HIR/VM differences and
zero unexplained historical/pre-join differences. The declared-record key
label-order case remains an explicit D-B12 historical-oracle defect; it is
not relabeled as an historical pass. The specification explicitly makes
record key equality/hash independent of label order, and the type checker
unifies closed rows by label. The correction uses rigid type equivalence
without changing actual key/schema/index or output order.

Both 369-cap raw memory sweeps reproduce zero pre-join/current-HIR outcome
differences. With cursor header and retained type payload tracked, first
successful VM caps are 12,160 bytes with optimization off and 11,840 on,
versus HIR's 7,936 and 7,616. The VM outcomes differ at 168 and 162 caps.
The historical oracle already differs physically at 58 and 52 caps from
current HIR. These observations preserve the physical overhead and its
source, rather than treating it as resource or RSS parity. Recomputed
results are in
`/tmp/qualification-join-oracle/archived_revalidation.json`.

The same retained-signature payload issue is being addressed consistently
for new asynchronous Map, Sort and sequence-bind continuations. Their
pending source changes and compiled checks require a new snapshot; this
join artifact does not certify them or the later host-ABI changes.

The qualification agent also independently reran three structural no-HIR
positive tests and the exact injected B14 bridge test against feature
artifact
`ec43d5fd157998308c4a3400876d92efef4245584c5d515b8ba7c4851b7125e1`.
All pass, with the artifact hash unchanged before and after. The positives
cover inert deferred construction, generic linear streams and generic
query ordering including the 6,000-row case. Commands and log hashes are
in `/tmp/qualification-phase3-review/nohir-tests.json`. This earlier feature
artifact precedes the later host-ABI and retained-signature accounting
edits; those changes still require a fresh structural-feature check.

D-B13 now records the separate evidence-integrity defect in the finite
register. Current-source strict records expose static and runtime refusal
counts and their exact total. Typed stream/query classifiers emit runtime
refusal events before a declined native protocol pulls input or earns an
owned/publication receipt. Observation mode preserves this as a reliable
ownership failure after an already-executed prefix; strict qualification
rejects it. The generator's 33 protocol tests pass independently, including
missing/malformed evidence remaining unqualified. A combined gate test run
also exposed an over-specific expected error string and a stale Preview
source-census anchor; both were reported for owner correction. This
document does not treat a failed integration check as a passing receipt.
