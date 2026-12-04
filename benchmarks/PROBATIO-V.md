# Probatio V (0.101.01): reference-entry attribution

This is an opt-in developer witness, not a backend selector or a production
cutover receipt. The production default remains HIR. Built with
`backend-audit`, the same binary can emit the existing schema-2 record
unchanged, or add bounded reference-entry attribution to it:

```sh
cargo build --locked --features backend-audit --bin flux
cargo test --locked --features backend-audit --test tooling probatio_reference
python3 -B benchmarks/transitus_test.py
```

For a single execution, set `FLUX_BACKEND_AUDIT=PATH`,
`FLUX_BACKEND_AUDIT_REFERENCE=strict` (or `observe`), and
`FLUX_BACKEND_AUDIT_TRACE_LIMIT=N` (1–256). Without a requested sidecar the
trace switches have no effect. Invalid trace options with a sidecar fail
before execution. The first N recursive entries are retained; execution
and aggregate accounting continue after the limit. A failed trace storage
reservation leaves counters intact and marks the trace incomplete. Missing
or incomplete attribution is not evidence of zero entries. The reproducer
reads one CLI execution per sidecar. The legacy reader keeps its 256 KiB
whole-file limit; use a shorter trace limit for multi-execution sidecars.

The optional `reference_trace` object has its own version. Its entries
include the chronological entry number, enclosing evaluator entry (if any),
admitted HIR expression and syntax IDs, half-open byte span, HIR family
and known native operation. These are coordinates in the admitted input;
authored data, text and host paths are not copied to the sidecar. Root/startup
stage is distinct from the immediate phase and origin. For example, a
callback can be reached while forcing an action root. The continuation field
identifies the actual enclosing evaluation boundary; for a VM-owned entry,
machine metadata separately identifies its function, PC, call instruction
and return continuation when available. A recorded phase never implies an
operation took place if no recursive entry occurred during it.

One recursive evaluator entry can dispatch zero, one or several HIR nodes.
Entries record actual dispatches and the first observed reason: reference was
selected, no executable image was available, or no executable edge was
eligible. If the entry actually transfers to the VM, the receiving expression
and function are recorded separately, even after an initial HIR dispatch.
Thus an HIR-to-VM transfer is neither VM-only ingress nor a VM-to-HIR
re-entry. In strict mode a refused re-entry records zero HIR dispatches.
Summed dispatches and refusals reconcile with the original counters on
complete traces; a bounded prefix can only provide lower bounds for them.

## Historical Linux developer-build evidence

Measured against the T.12 baseline (`ed3623c6cffce3de114ed85dff569a38f8615cf1`)
with this instrumentation applied. The reproduction script compares each
trace-enabled run against the same program and policy without tracing. It
requires exact legacy receipt, stdout, diagnostic and exit-status agreement,
and verifies explicit internal execution witnesses for both optimisation
settings. To reproduce this table, use the archived instrumentation build,
not a later backend, and select its profile explicitly:

```sh
python3 -B benchmarks/probatio_v.py /path/to/archived/flux \
  --profile probatio-v-archive --json /tmp/probatio-v-archive.json
```

The optional JSON report retains each entry, the selected profile, the binary
digest, and the case/optimisation identity; it is not needed for normal builds.

| Workload | Ref. entries (off / on) | Startup | Root construction | Root force (off / on) | HIR → VM | Strict refusals |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [Query → stream → fold → ready packed](nucleus_ii/ready-in-query.flx) | 37 / 37 | 21 | 1 | 15 / 15 | 1 | 0 |
| [Reduced query](probatio_v/query-min.flx) | 28 / 28 | 20 | 1 | 7 / 7 | 1 | 0 |
| [Optional/Result traversal](traversatio_v/owned-contextual.flx) | 42 / 42 | 0 | 1 | 41 / 41 | 6 | 0 |
| [Reduced traversal](probatio_v/traversal-min.flx) | 18 / 18 | 0 | 1 | 17 / 17 | 2 | 0 |
| [Staged numerical input](nucleus_ii/staged-once.flx) | 29 / 27 | 1 | 1 | 27 / 25 | 0 | 0 |
| [Reduced staged input](probatio_v/staged-min.flx) | 25 / 23 | 1 | 1 | 23 / 21 | 0 | 0 |
| [Opaque stream](probatio_v/opaque.flx) | 18 / 18 | 6 | 1 | 11 / 11 | 1 | 1 |
| [Reduced opaque stream](probatio_v/opaque-min.flx) | 17 / 17 | 5 | 1 | 11 / 11 | 1 | 1 |

- **Query:** Three global initializers (one table and two dense arrays)
  account for 3 direct entries and 18 recursive operand entries. The root
  contributes 1 construction entry, 4 block-step/tail entries, 8 operand
  entries and 3 result-settlement entries. An operand call dispatches in
  HIR and then transfers to the named query image. The VM owns the query,
  stream and fold thereafter; only the optimised setting commits the ready
  packed site.
- **Traversal:** No startup entries occur. The 41 root-force entries split
  into 7 block-step/tail entries, 28 operand entries and 6 result-settlement
  entries. Six operand calls dispatch in HIR and then transfer into the VM,
  where six traversals publish and eight callbacks return. The preparation
  and printing outside those islands remain HIR.
- **Staged numbers:** No VM image is available with either policy, and no
  VM ready-packed commit or replay is recorded. The staged producer prints
  exactly once in both cases; changing the numerical policy does not turn
  the producer into a compiled activation site. The detailed trace records
  the actual reference route, not a hypothetical reason internal to the
  numerical optimiser. This matches the reviewed
  [ready-site lowering](../src/compiler/hir/executable/ready_packed.rs):
  it requires an eligible named monomorphic callable with already-bound
  real-array formals, rather than a print operand built from `^? ! leaf`.
  The trace does not certify a safe replay boundary for staged input.
- **Opaque stream:** The draining function is admitted, but its stored
  stream invokes a synchronous callback: `stream.unary` requests evaluation
  of the callback's `+` expression (bytes 74–80) while the VM executes
  `stream.collect`. The VM instruction has no native continuation on this
  path. Strict mode refuses that single entry before dispatch and preserves
  exactly one prior `before` effect. Observe mode reports re-entry without
  refusing it; its distinct status and output are intentional.

These are reproduced workloads, not broad execution-closure, throughput,
or cross-platform results. The two mixed workloads still fail the VM-only
gate at that baseline. Probatio V instrumentation itself did not change an
admission or ownership decision.

## Live post-Initium II check

For the current checkout, use the separately verified post-Initium profile:

```sh
python3 -B benchmarks/probatio_v.py target/debug/flux \
  --profile post-initium --json /tmp/probatio-v-initium.json
```

The query and reduced query record 16 and 8 recursive entries respectively
under both optimisation policies, with three verified eager publications
and no reference entry during startup. The staged case records 28 / 26
entries, and the reduced staged case 24 / 22. Their single eager binding
is constructed inertly in the VM; neither case records a ready-packed
commit or replay. All four resulting roots are still mixed. The traversal
counts and the opaque callback refusals remain as in the historical table.
These live expectations do not redefine the historical baseline.
