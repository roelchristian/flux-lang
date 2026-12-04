# B.16: verified executable reuse in repeated embedding runs

Explicit VM execution can retain one positive, independently checked
executable plan per admitted HIR graph. Cache identity is the exact
lexical admission generation. Source text, paths and numeric expression
IDs are not cache keys. Clone and raw re-admission discard the entry,
including when raw validation subsequently fails. HIR and developer
Preview do not consult or populate the cache.

An execution still checks options, cancellation and startup/root ownership,
and builds fresh runtime state, host authority and resource accounting.
The active evaluator retains its own admitted callable descriptors. A
host callback that re-admits the same graph and runs it again gets a new
generation without invalidating the outer continuation's identity checks.

The focused regressions cover cold/hit selection, unchanged per-run
publications, failed admission, current host permissions and options,
and same-graph host re-entry followed by the checked evidence, captured
and staged-tuple call paths.

```sh
cargo test --locked --features backend-audit --lib vm_plan_cache
```

For release measurement, compare the initial execution and many fresh
executions of the same already prepared or independently admitted graph
in a single host process. Use newly prepared and raw readmission runs as
cold controls; a one-shot CLI process does not exercise a warm cache.
Attribute executable admission separately from initialization and root
execution. Retained image metadata lives with the admitted graph rather
than in its per-run budget; measure peak process memory and retention as
well as elapsed time. The regressions establish reuse and semantics, not
a speedup or a production performance gate.

## T.C.04: ready-entry coordinates, not runtime eligibility

After verification, each physical image records the ready named bodies and
startup comparisons it already owns, indexed by its function and exact entry
PC. The record contains the authored root, destination and `Finish`; it has no
runtime values, shape, fuel decision, numerical candidate or result. An empty
image index allocates no backing. Re-admission rebuilds the image and its index
as one unit. Preview and strict VM keep their original eligibility rules.

Use [the repeated two-cell comparison](ready-entry-short.flx) to isolate
entry overhead from large array kernels. For each exact baseline and candidate
release binary, run this diagnostic check separately from uninstrumented,
alternating timing pairs:

```sh
FLUX_OPTIMIZE=1 FLUX_EXECUTION_METRICS=1 FLUX_MACHINA_METRICS=1 \
  flux --backend vm phases benchmarks/transitus/ready-entry-short.flx
```

Expected output is `[1b 0b]`; strict VM owns 256 ready commits, has no HIR
entries, and uses the same 6,670 logical work units as HIR. With optimisation
off the ordinary path has zero commits and the same output and work. Record
cold executable admission as well as evaluation, including a scalar-only
no-ready control; the index shifts checking to admission. Retain the existing
8,000-cell eager comparison and its headroom-miss control to distinguish this
entry change from packed numerical costs. These probes are not speedup claims.
