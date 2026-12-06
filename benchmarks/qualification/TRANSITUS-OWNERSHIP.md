# 0.98.11: sampled, per-case Transitus ownership

This is a semantic verification slice for the audited Transitus draft. It does
not select the VM by default, change the runtime or strict cutover gate, or
certify readiness or performance. The initial baseline is exact #257,
`782c0296fb0c9eb22ee3aadb6828263422b7edec`.

## Run

Build the CLI from that checkout with Rust 1.85 and `backend-audit`. Supply
the expected SHA-256 from the audited artifact you selected. The runner checks
identity before and after the suite; a matching digest is not itself proof
of how the artifact was built.

```sh
cargo +1.85.0 build --locked --features backend-audit --bin flux
python3 -B benchmarks/qualification/transitus_ownership_test.py
python3 -B benchmarks/qualification/transitus_ownership.py target/debug/flux \
  --binary-sha256 EXPECTED_SHA256 > ownership.json
```

The runner gives each subprocess its own temporary fixture snapshot and
checks the bytes again afterward. Each case is executed with both optimizer settings and both
Registrum states (flag unset versus explicit opt-in). Each audited invocation
uses a new sidecar and is compared with a plain invocation. No row from a
different command, run or fixture can satisfy a case. Multiple records in a
single sidecar, duplicate keys, incomplete or contradictory records, and a
missing witness for a known execution fail the gate. This checker pins the
exact #257 schema-2 path inventory; additions require separate review. For
example, a row with no VM instructions cannot claim a VM callback return,
but can report backend-independent packed matrix completion. The report records the
actual invocation, input hashes, optimization and selection settings, and
the individual witness.

## Current candidate collection

Use the clean Rust 1.85.0 release artifact built with `--locked --release
--features backend-audit`. Record the full source revision, toolchain, features
and binary digest in its build receipt and use that digest below.

```sh
python3 -B benchmarks/qualification/transitus_ownership.py target/release/flux \
  --strict-candidate --binary-sha256 EXPECTED_SHA256 > ownership.json
```

The candidate mode samples explicit HIR and explicit VM under both optimizer
policies, with audit parity and fresh fixture snapshots. HIR must record
reference execution. VM must supply a complete empty reference trace and the
exact operation witnesses on each execution. The fold and sequence fixtures
now require VM ownership. The REPL exercises two evaluations and checks each
receipt independently. `check` and `:type` still require an absent sidecar.
This report covers sampled CLI routes. The strict historical ingress gate
also exercises public embedding.

## What the historical matrix establishes

| Cases | Default (flag unset) | Registrum opt-in | Narrow witness |
| --- | --- | --- | --- |
| Ordinary file, `run-hir`, profile, phases | HIR | VM | Closed root constructs and forces once, with no HIR node or root-driver entry |
| Reusable ordinary suspension | HIR | VM | One nested action constructed, exactly two successful nested returns |
| Strict staged fold | HIR | Mixed | Twelve real fold-stage resumes and six VM callback returns; the HIR driver still runs |
| Unsupported sequence | HIR | HIR | Real fallback and complete image decline, not a VM result |
| Evaluated REPL scalar body | HIR | VM | This eligible synthesized action root and its ordinary call share one image |
| `check` and REPL `:type` | Non-executing | Non-executing | Exact output with no sidecar, not a VM ingress |

Ordinary file execution and `run-hir` are distinct CLI invocations that share
the runtime's `cli` witness label. The gate neither invents a different label
nor treats one execution as evidence for both commands. Profile comparisons
cover logical work and I/O counts, not physical memory. Phases only validates
the diagnostic field names required by that ingress; its durations are
discarded. No wall-clock, RSS or throughput result is reported.

The first Rust 1.85 x86-64 Linux debug run observed 32 independent runtime
witnesses and eight non-executing cases across four policy/selection settings
per fixture. This did **not** test an opt-in public embedding route, general
shape returns, generalized traversal, effect handling or arbitrary action or
callback ownership. In particular, six scalar callback returns do not imply
the VM owns the fold's two-stage setup or its HIR wrapper. No witness key is
inferred for an operation the audit does not observe.

The [strict cutover gate](TRANSITUS.md) remains separate and blocked until
one verified backend owns admitted startup, continuation and action
force/return, pending shape checks, and all executing ingress paths. A
sampled pass here never fills a production receipt or changes the selected
backend.
