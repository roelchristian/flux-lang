# 0.91.08 Transitus: production cutover gate

**Blocked: do not switch the default or delete the HIR evaluator.**
The versioned [Transitus D acceptance contract](../docs/transitus-d.md)
now governs final qualification. `--cutover` requires its independently
accepted twelve-gate evidence archive as well as the existing build/review
receipt and all executable checks below. Earlier partial receipts cannot
bypass that contract.
The integrated Nucleus preview runs selected admitted scalar, control and
native regions, but HIR still dispatches expressions and owns important
callbacks and control paths. A nonzero instruction or kernel count proves
only entry to the measured region, not an end-to-end executable route.
This draft installs evidence and a gate; it does not enact 0.91.08.

For strict pre-switch evidence collection, use `--qualify-candidate`
instead of `--cutover`. Compile the candidate copy of the independent
embedding probe with the additional rustc flag `--cfg transitus_candidate`;
the historical build uses the source without that flag. This mode selects
explicit VM on every candidate ingress, requires matched build identities,
and does not require a completed census or D review merely to reproduce
open blockers. Its strict reports remain non-certifying and
`cutover_eligible` stays false. See [Consummatio](../docs/transitus-d.md) for
the evidence/review/default-switch sequence.

## Build the two implementations and replay the gate

The checked source/HIR oracle is the merged 0.90 tree at
`a507ce80dda58cb3b24b459bd1ca180fdb25e5f6`, not the current candidate with
a flag switched off. The reference keeps the old tests and runtime fixed
during the change. Pin the same Rust toolchain, CPU target, locked features
and release profile for the reference and candidate; record both full Git
object IDs and use clean, distinct Cargo target directories. Enable the
candidate's developer-only witness with `--features backend-audit`.
This feature does not select a backend or change Flux's observable semantics. Keep the
binaries immutable during the gate. The checked-in harness and fixtures
belong to the candidate checkout. No access to GitHub or Cargo is needed at
measurement time.

In each checkout use `CARGO_TARGET_DIR=/absolute/path/to/its/target cargo build
--release --locked --lib --bin flux`. Compile the same independent probe
against each artifact, with the same toolchain (repeat with each `TARGET`):

```sh
rustc --edition=2021 -D warnings -C opt-level=3 \
  -L "dependency=$TARGET/release/deps" \
  --extern "flux_lang=$TARGET/release/libflux_lang.rlib" \
  benchmarks/transitus/probe.rs -o "$TARGET/transitus-probe"

python3 -B benchmarks/transitus_test.py
python3 -B benchmarks/transitus.py "$REFERENCE/release/flux" "$CANDIDATE/release/flux" \
  --reference-probe "$REFERENCE/transitus-probe" \
  --candidate-probe "$CANDIDATE/transitus-probe" \
  --cutover --receipt /absolute/path/to/build-and-review.json \
  --consummatio-receipt /absolute/path/to/consummatio-review.json
```

Without `--cutover`, stdout/stderr, exit, exact source spans and profile
charges are still checked. Use `--registrum-preview` to opt into the existing
scalar route on the CLI, `--audit-preview` to verify real sidecar rows
without a release receipt, or `--skip-perf` when measuring performance is
not appropriate. `--registrum-preview` does not select a backend for the
embedding probe. An overall success exit means **calibration passed**;
`cutover_eligible` is always false. Audit calibration reports whether each
observed request was HIR, mixed, VM-only or not entered; a route label
is checked against its actual counters even in preview. Compare exactly the same files,
including imported modules, under both policies. The report records file
and binary hashes; do not substitute a different binary into an earlier
receipt.

## Positive execution evidence

Implement a test/diagnostic sink, not a backend selector. Every execution
on the candidate appends a JSONL record to the fresh output path supplied
in `FLUX_BACKEND_AUDIT`. An embedding client must get the same proof via
the in-process runtime entry, not by launching the CLI. The environment
variable is confined to the witness build or test observer; no ordinary host
operation or Flux code should learn it. Route values used by the runner
are `cli`, `repl`, `embedding`, `profile` and `phases`; the
compatibility alias `run-hir` is also covered as a `cli` route.

Example record shape (counts are illustrative, not an assertion about
the current runtime):

```json
{"schema":2,"route":"cli","backend":"vm","image_entries":1,"vm_instructions":42,"hir_eval_entries":0,"hir_fallback_entries":0,"hir_root_action_entries":0,"unsupported_entries":0,"paths":{"scalar":8,"direct_call":4,"tail_transfer":3}}
```

Count only validated instructions actually dispatched. Record an execution
at its outermost request, including graceful failure or cancellation;
do not emit phantom runs for `check`, `interface`, `:type`, or failed
admission. Count entry to recursive HIR interpretation and every per-node
fallback from the actual fallback path, not from flags. Also count
entry to the legacy root action driver independently of node dispatch.
A checked scalar image can hand its result to that driver even if no HIR
node was evaluated. Both kinds of legacy activity disqualify cutover. Count feature paths
where checked operations execute, not when syntax is seen or their image
is lowered. This distinction applies especially to suspended actions,
effect authority, capture, callbacks, packed/fused execution and demand.
Shared leaf kernels are allowed, including reference arithmetic and
speculative numerical replay inside an admitted ordered kernel. A synchronous
kernel invoking Flux recursion on the old evaluator is **not** a leaf
kernel. Retain the strict negative test that injects a fallback and verifies
the audit and runner reject it, even if all observed output agrees.

The runner checks that the audit does not change values, output, fault or
exit, requires positive route/feature attribution, and rejects nonzero
fallback, unadmitted evidence or unsupported execution on any row.
It requires bounded, complete UTF-8 JSONL, rejects duplicate keys, and
checks the scalar path against actual VM instructions. The audit is a
runtime observation from the supplied artifact, not independent build
provenance.

For the audited qualification execution only, the runner requests
`FLUX_BACKEND_AUDIT_REFERENCE=strict`. Each row must explicitly report
`reference_audit: "strict"` and zero for both `reference_eval_entries`
and `reference_reentries_refused`. Existing `hir_eval_entries` counts
HIR node dispatch, not entry into `Eval::eval`: the first decision inside
that method might enter a VM island without dispatching a HIR node.
The optional witness measures true entry before that decision. While an
admitted VM is active it refuses reference re-entry; elsewhere it records
it without enrolling or selecting a backend. An absent zero is not
evidence. Calibration still accepts the unchanged legacy schema-2 rows
without this opt-in. See [PROBATIO-REFERENCE.md](PROBATIO-REFERENCE.md).

For multiple executions in one process the runner binds witness requirements
to ordered observations: exactly two evaluated REPL inputs and five
embedding executions (source, prepared without force, prepared denied,
admitted replay and cancelled execution of a prepared program). Evidence from one row
does not count for another. A required zero operation count must be present
rather than inferred from a missing field. Separate `check` and REPL
`:type` invocations must produce no sidecar at all. These tests do not
claim coverage of unexercised HIR variants or prove correctness of the
underlying instrumentation.

### Current implementation of the witness

A build without `backend-audit` ignores `FLUX_BACKEND_AUDIT`. In the
opt-in build, only a nonempty path enables an append-only sidecar; it
does not opt into Registrum. The observation attaches at the common
runtime ingress after HIR/image admission, outside the borrowing
evaluator, and writes exactly one record even when runtime returns a
controlled fault. No record certifies a panic, a failed frontend or a
type-only command. Host-observer I/O is independent of Flux output and
grants. An unavailable/partial sidecar fails the harness, not the user's
program.

Scalar image entry and actual HIR fallback counts use the existing
`ExecutionMetrics` machinery. The audit reuses counters already attached
to `phases`; it does not evaluate twice or collect a second set of
per-operation counters. Current preview scripts legitimately report
`"mixed"`: scalar code may execute inside a HIR wrapper. A reference
run reports `"hir"` without claiming a VM fallback. Neither passes the
strict gate.

The integrated audit reuses the existing Continuatio and Nucleus
counters, under deliberately narrow field names:

| Preview event | What it proves | What it does not prove |
|---|---|---|
| `selected_match_arm_body`, `selected_recovery_arm_body` | A verified body entered the VM for the dynamically selected arm | VM ownership of patterns, guards, boundary dispatch, or propagation |
| `strict_fold_vm_returns` | A completed scalar callback returned directly to the native fold driver | VM ownership of all callback prefixes and other traversal domains |
| `strict_fold_stage_resumes` | The strict ordered fold resumed | That the resumed stage ran in the VM; immediate and HIR prefix stages also count |
| `dense_vm_native_dispatch`, `query_vm_native_dispatch`, `stream_vm_native_dispatch` | A verified VM native call reached its descriptor and dispatched | Admitted result completion or structural, relational, and stream coverage beyond these sites |
| `packed_matrix_completed` | The packed matrix product returned successfully | Which backend owned the call; the same leaf kernel is reachable from HIR |

These are not aliases for `native_callback`, `pattern_match`,
`typed_propagation`, `packed_kernel` or `fused_kernel`. The strict gate
will not be satisfied by a selected scalar arm, a packed HIR product, or a
VM shape consumer after a fused HIR schedule.

The separately reviewed receipt is an external review assertion, **not**
a replacement for the audit. It has `schema: 1`, exact
`reference_revision`, full `candidate_revision`, `profile: "release"`,
`rust_toolchain` (use `rustc -vV`), and `binaries` mapping
`reference`, `candidate`, `reference_probe`, `candidate_probe` to
their SHA-256 hashes. `production_census` maps each of the groups below to
`"complete"` only when its complete source inventory was inspected and
independent tests passed. `unsupported` must be an empty list. The receipt
is supplied by the reviewer; the runner records it, compares the digests
and rejects absent or incomplete declarations. It cannot infer trusted
build provenance from a hash alone.

| Required census key | Independent release review |
|---|---|
| `hir_nodes` | Every admitted HIR variant and edge handled by VM lowering; no catch-all decline, partial/root scalar interpretation or ignored runtime condition. Test malformed registers, branches, operands and relocation. |
| `types_and_evidence` | Authoritative HIR admission unchanged. Cover nominal and structural values, rows, constraints, effect sets, abstract constructor identity, checked coercions and pending shape obligations. Test forged types/evidence before execution. |
| `scalar_ops` | Cover supported numeric domains and width, representation/scale, exact widening/limits, intermediate work and source faults; no arithmetic reassociation. |
| `native_operations` | Audit the checked registry, descriptors, dynamically resolved native values and reference kernels, not only operations sampled here. Cover arrays, tables, deferred queries, streams, I/O, result construction and native resource policies. |
| `callbacks` | Direct and indirect saturation, partial/surplus invocation guards, captures and recursion, abstract witnesses and native callback resume/order. Ordinary tail recursion must not grow the Rust stack proportionally. |
| `effects_and_control` | Pattern arms, propagation, suspend/force, denied authority, cleanup precedence, cancellation checkpoints and ordered effects; no memoized results across executions. |
| `entry_points` | CLI normal run and checked alias, profile/phases, REPL evaluation/view and public embedding including admitted raw HIR; only one production evaluator reachable. Check/front-end commands do not force values. |
| `production_reachability` | Inspect all runtime ingress, dynamic call/dispatch, profiles, tooling, internal bridges and Cargo feature configurations. No separately user-selectable backend or runtime fallback into old HIR. |

### Performance, semantic variance and deletion

- The checked packed, packed-matrix and fused fixtures from Nucleus
  silently assert known values and shape. Linux `wait4` samples per-child peak RSS (KiB), not
  `RUSAGE_CHILDREN` accumulated across earlier children, and not Flux
  tracked capacity. Warm each build once; alternate pair order for at
  least nine release measurements. Keep audit and profiling disabled during
  measurements, and audit matching unmeasured CLI and phase routes to
  prove the packed/fused kernels actually ran.
- Record frontend phase timings, standalone VM image lowering
  (`exec_lower_ns` on the candidate), evaluation, whole-process wall
  samples and load. Gate per-workload medians for optimized execution
  and peak RSS at candidate/reference ≤1.10. Run on a dedicated host;
  retain all samples and investigate noise, not just the fastest pair.
  End-to-end wall samples include startup and measurement polling and
  are informative, not a gate. Scalar speedup targets are separate
  engineering benchmarks; sample parity is not a speedup claim.
- Logical admission/work, error precedence, exact representation and
  wire bytes are semantic. Improved physical layout can change peak
  storage and the affected physical allocation cutoffs. Profile tests
  intentionally compare work and wire counters, not physical equality.
  Cancellation is induced by a controlled host call, not a wall timer;
  the exact authored span and ordered effect prefix must match.

After the gate is green in an independently reviewed staging commit,
route all runtime ingress to the validated executable. The public
`hir::ExecutionIr` borrow and read-only admission stay; raw graphs still
must independently validate. Keep native leaf kernels, the authoritative
resource/host checks, suspension replay and optimized-kernel reference
paths as needed. In particular, do not replace strict failed effects with
a runtime choice of evaluator. A `run-hir` spelling may stay as a documented
checked-input alias to the **same** VM, not as a backend toggle; remove
the preview flag and temporary UI in the final production patch.
Remove the old recursive evaluation, HIR call preparation and fallback
dispatch only after proving there are no remaining production callers.
The pinned Git revision serves as the ongoing external HIR oracle; do
not leave a production or user-dispatch path to it. Rerun the complete
gate, corpus and test suite after deletion. Any failed gates, missing
audit rows, unsupported cases or timing regressions block release.

## Current evidence and unresolved gates

The debug calibration compares the pinned merged 0.90 CLI and the
instrumented Nucleus integration and uses separate debug embedding
artifacts. It is neither a release build receipt nor proof of cutover. An absent or synthetic census must never certify
this work. The strict gate already rejects HIR and mixed paths even
when the audited results and diagnostics agree.

| Still blocked | Required before cutover |
|---|---|
| Runtime ownership and default routing | Lower each authoritative HIR family and exit path, including generic application/partial/shape-return and initializers; certify script, profile, phases, REPL and public embedding under the same VM default. Except for the closed scalar checkpoint, authored root orchestration and unsupported islands remain HIR. |
| Typed control | Own scrutinee/guard selection, typed recovery and lexical propagation end to end. The measured selected body events leave their owner in HIR. Fatal errors must never enter typed recovery. |
| Suspension and explicit force | Extend the closed scalar construction/force proof to remaining admitted actions. Prove no host interaction during admission/construction, current authority at the actual operation, independent repeated force, cancellation at the authored checkpoint, and unchanged fatal/typed distinction. |
| Cleanup and resource continuations | Demonstrate cleanup via the same checked control machine on normal and typed-failure exits, fatal bypass where specified, and independent native RAII under cancellation. Avoid effect replay or running later cleanup after fatal errors. |
| Native and dynamic coverage | Verify generic callback routes, query/stream materialization, suspension/effect-aware traversal, and all authoritative type/evidence families. Existing synchronous native callback bridges and the HIR numerical DAG and projected sorts remain, including pre-operand fusion. |
| Release performance and external review | Separate executable lowering time, collect matched optimized release pairs and Linux RSS on a quiet host, inspect every authoritative class and production call chain, and generate the truthful build/review receipt only after that review. |

### Recorded preview, not release sign-off

On the production tree at Nucleus `884287c` (reviewed `9444503`
adds tests only), the developer debug witness matched 98 comparison
cases under each launch mode. Default execution emitted 108 HIR records
and no VM-only records. The opt-in launch emitted 68 mixed and 40 HIR
records, including the fallback diagnostics of the unchanged embedding
default. It matched the expected selected body counts (match 3,
recovery 1), strict fold (12 resumes, 6 VM returns), and actual native
dispatch (dense 1, deferred query 2, stream 4). The packed matrix
completed through both paths. Running the strict audit reader on real
default and opt-in sidecars rejected both as not VM-only.

The Nucleus team's distinct 11-pair release sample for reviewed
`9444503` crossed its 10% threshold: packed expression +39.4% and fused
comparison +11.3% versus the pinned 0.90 reference; the same-source
packed expression was +13.9% with the VM opted in. The packed matrix
product remained within threshold in both comparisons. These are
observed sample medians, not a claim about sustained throughput or
Transitus release measurements. No matched, VM-only Transitus release
receipt exists.

Revised Nucleus `9b81e5e` deliberately leaves shape-only consumers of
packed and fused expressions on their HIR route. A faster sampled
fallback does not resolve Transitus's execution ownership requirement.
Packed matmul/dot and selected query/stream native descriptors remain
separately visible in the audit.

The revised Nucleus paired release gate passed its dedicated 61-pair
repeat against pinned 0.90 (packed expression +6.8%, fused comparison
+5.9%, packed matrix −0.35%) and its 31-pair same-tree control.
The corrected 31-pair repeat against pinned 0.90 that first measured
+10.2% for the packed expression remains disclosed. These results
qualify the deliberately narrower Nucleus contract, not an all-VM
Transitus run or its whole-process RSS gate.

### Mandatory root work versus callback-only execution

An authored script or evaluated REPL expression enters through an
Action wrapper. At the schema-2 baseline the legacy wrapper and force
were mandatory, even for `! =>` with result `0n`. A scalar callable,
selected arm-body code, or a scalar fold callback below that wrapper
does not remove the uncovered root work.

The [closed scalar checkpoint](TRANSITUS-ROOT.md) covers verified
declaration-free and step-free plain suspensions with supported
natural/unit tails. Under developer opt-in, the ordinary script
`! =>` followed by `+ 20n 22n` exits 42 and witnesses actual VM
construction, force and instructions with zero HIR/root/fallback
entries. The untouched default still uses HIR. An effectful, stepped,
capturing or typed-result root still uses its legacy path; the
checkpoint is not a general suspension calculus or release sign-off.

The smallest public all-VM success observed is an initializer-only
embedding request with developer Registrum opt-in:
`flux_lang::run_source("value := 1n\n")`. It has no action entry,
returns status 0 and prints nothing, and witnesses one image entry
and four VM instructions with zero HIR nodes, fallback, or root action
entries. The shared host initialization shell still installs and stores
declarations. The source CLI requires an executable action root.

A raw scalar entry assembled from that admitted literal through
`ExecutionIr::admit` is different. The scalar image returns, then the
legacy root action driver rejects it with `R0001: expected a suspended
action`. It reaches no HIR expression node, but audit schema 2 records
one legacy root action entry and classifies it as mixed. This is a
regression test, not a supported user program or sign-off on raw
scalar entry execution.

The fallback and HIR evaluator are deliberate retention in this draft.
Do not open an unblocked cutover or publish the numbered release until
the strict gate passes. No default or language syntax changes are
included.
