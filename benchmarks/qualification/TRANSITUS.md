# 0.91.08 Transitus: production cutover gate

**Blocked: do not switch the default or delete the HIR evaluator.**
The versioned [Transitus D acceptance contract](../../docs/transitus-d.md)
now governs final qualification. `--cutover` requires its independently
accepted twelve-gate evidence archive as well as the existing build/review
receipt and all executable checks below. Earlier partial receipts cannot
bypass that contract.
The checked HIR evaluator remains the production default while execution
closure and controlled release performance qualification are outstanding. A nonzero
VM instruction or kernel count proves only the measured route; production
cutover requires the complete ownership census and release evidence below.

For strict pre-switch evidence collection, use `--qualify-candidate`
instead of `--cutover`. Compile the candidate copy of the independent
embedding probe with the additional rustc flag `--cfg transitus_candidate`;
the historical build uses the source without that flag. This mode selects
explicit VM on every candidate ingress, requires matched build identities,
and does not require a completed census or D review merely to reproduce
open blockers. Its strict reports remain non-certifying and
`cutover_eligible` stays false. See [Consummatio](../../docs/transitus-d.md) for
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
  benchmarks/qualification/transitus/probe.rs -o "$TARGET/transitus-probe"

python3 -B benchmarks/qualification/transitus_test.py
python3 -B benchmarks/qualification/transitus.py "$REFERENCE/release/flux" "$CANDIDATE/release/flux" \
  --reference-probe "$REFERENCE/transitus-probe" \
  --candidate-probe "$CANDIDATE/transitus-probe" \
  --cutover --receipt /absolute/path/to/build-and-review.json \
  --consummatio-receipt /absolute/path/to/consummatio-review.json
```

The fuel cases bracket the first tail transfer at work limits 24 and 25.
Both require the authored fault and an exact transfer count. The original
boundary case requires a direct typed raise and a selected recovery arm.
Its companion exercises a nested suspension, typed Result propagation,
and an ordered match. The fatal recovery case requires the authored
division error and zero typed raises, propagations, and recovery arm
entries. Every case still requires strict VM ownership.

The generated packed expression and comparison cases require dense VM
dispatch and exact counts for completed startup initializers and numeric
calls. The comparison must commit its ready kernel once with optimization
enabled. With optimization disabled it must execute the authored operations
without attempting a ready comparison. The optimized matrix case also
requires a completed packed matrix product.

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
without this opt-in. The strict reference-entry checks remain mandatory for
qualification.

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

## Current qualification status

The checked HIR evaluator remains the production default. Programme C is
active, and controlled release performance qualification remains outstanding.
A sampled VM-only route, passing calibration or local speedup does not satisfy
the production census, independent release review or controlled performance
requirements above. Preserve every unresolved requirement until the cutover
has been reviewed and the complete gate rerun after evaluator retirement.

Use the [current source census](../../docs/transitus-census.md) to inspect
ownership boundaries and the [Programme C protocol](transitus_c/T.C.01.md)
for current per-process and embedding measurements. Historical preview
observations and obsolete milestone descriptions are available at the
[pre-Purgatio revision](https://github.com/roelchristian/flux-lang/blob/b174e44e76b60b4f2216bdaf46ddd76be99978f7/benchmarks/TRANSITUS.md).
