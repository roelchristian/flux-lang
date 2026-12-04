# Traversatio VI: exact two-producer seeded reduction

`dynamic-seeded.flx` selects one of two authored reducers at runtime. Both
first-stage functions really execute and return a closure before the item
argument is applied; the second stage is not interchangeable between
producers. The same source exercises fold, seeded scan and their empty paths.

The first admission cohort is a plain whole-action image without imported
startup values. The accumulator and item are closed primitive types and
the alternative paths are not shaped. The independently verified image
names one exact first-stage body and partial prefix for each producer and
exactly one saturated second-stage target for each. The first nonempty demand
selects a path from the live reducer using its executable body and bound
count. All further requests use the existing ordered seeded fold continuation.
Empty inputs never select a path or apply a reducer. A third possible
producer or several residual owners for one producer remain unsupported,
as do opaque callable formals, open evidence and general contextual or
effectful traversal. This is not the complete T.B.10 or a cutover decision.

From a candidate checkout:

```sh
cargo test --locked --lib dynamic_seeded
cargo run --locked -- --backend hir benchmarks/traversatio_vi/dynamic-seeded.flx
cargo run --locked -- --backend vm benchmarks/traversatio_vi/dynamic-seeded.flx
```

The fixed stdout is:

```text
fold before
7
scan before
[1 -2 -4 -5]
1
[1]
after
```

Checked against the reference with 224 authored work units. Successful
strict execution must record four sites, six prefix entries and returns,
six item entries and returns, two fold and two scan publications, and zero
HIR dispatch, root or fallback entries. Both optimization policies also
check failure provenance, all smaller logical-work limits and the authored
cancellation polls. Legacy Preview and the production HIR default do not
admit the new producer-choice cohort.
