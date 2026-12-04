# Compositio (0.101.06): compose startup and root ownership

Compositio composes the independently verified Initium II startup with
Radix's action root. It does not merge their code arrays, add an evaluator
bridge or change the production default. Explicit VM selection can use a
composed action; developer Preview retains the Initium-era mixed route.

The action image imports **values**, identified by their authored HIR
symbol, initializer expression and exact lexical root-slot index. It
cannot import initializer functions or a program counter from another
image. Independent executable admission and program admission match the
complete ordered list to the same admitted HIR startup that will run. The
host already waits for startup to return successfully before constructing
or forcing the entry. Action constructors are still inert; host capability
checks and output/cancellation checkpoints remain at the existing force
boundary. An incomplete startup is refused before effects in explicit VM
mode.

The composed-region native admission adds only the exact callback-free
table-to-rows boundary: a checked, bounded closed table row type must be
identical to the result sequence's row type. It uses the shared table
materializer and its ordinary work and memory policy. It does not extend
general native admission to sequences of records, run stored deferred
queries, or allow an opaque native operation that might call HIR. Within
the action image, ordinary calls and the existing query, stream, seeded,
packed and traversal continuations keep using the same machine.

## What moved and what the gate checks

The pinned historical query trace had 37 reference entries. Initium moved
the first 21: five for the table initializer, nine for the left array,
seven for the right array. The remaining 16 comprise one root constructor,
one fallible body, four entries for the first print, six for the main
print (including the row projection, named query call and its argument),
and four for the final print. The historical traversal trace had 42
reference entries and no eager initializer; the current explicit VM lane
uses Radix for its root and all six calls. Historical counts remain a
calibration of earlier backends, not the target for explicit VM today.

The acceptance tests compare explicit HIR and verified VM on the same
source and binary under both optimisation policies:

- Full and minimised query and traversal, with exact stdout and logical
  work. Strict runs require zero reference entries, refusals, old root
  entries, fallback and unsupported admission. The earlier tracks remain
  independently measured by the benchmark receipts.
- Three ordered eager publications before the query root, with one query
  callback and publication, two stream callbacks and one publication,
  two returns from each of the two curried fold stages, and one fold
  publication. The first stage only binds an argument; it has no body
  entry. The packed candidate commits only with optimisation.
- Six full-traversal publications and eight callback returns; the
  minimised version has two publications and four returns. Typed failures
  suppress later demand.
- Closed Rows preserves table row order, field order and typed empty
  output. Independent checker tests reject swapped, missing, wrong-slot
  and foreign-HIR imports and a same-row projection descriptor borrowed
  from another authored instruction or finishing at the wrong boundary.
- Earliest shape, work, native callback, host authority, output and
  cancellation failures keep the reference's diagnostic and observed
  effect prefix. A previously observed host effect is never replayed.
- Verified startup cannot authorize a legacy terminal whose demand graph
  does not prove ownership. Stored opaque callback cases and genuinely
  unowned programs remain outside this cohort.

```sh
cargo test --locked --features backend-audit --lib compositio
cargo test --locked --features backend-audit --test tooling compositio
```

This is the named composition gate, not general deferred query/stream
admission, generic callable closure or production cutover qualification.
