# Explicit mergeable summaries

[Aggregation](aggregation.md) models sequential steps. A separate
`mergeable[~a, ~s, ~b]` witness supplies a state identity, an input
`lift : ~a -> ~s`, a `merge : ~s -> ~s -> ~s` and a
`finish : ~s -> ~b`. The
[example](mergeable-demo.flx) computes an exact mean by merging integer
sums and natural counts, then dividing once.

`run W SOURCE` starts at the explicit `identity`. For each item in
Foldable order it runs `lift ITEM`, then `merge STATE LIFTED`. It calls
`finish` once after a successful fold, including an empty one. Use
`to_aggregation W` to combine it with the sequential adapters or
`run_stream` in the aggregation module.

`run_chunks W CHUNKS` accepts a sequence of explicit sequence chunks. It
folds each chunk from the identity and merges its finished **state** into
the running outer state before processing the next chunk. An empty chunk
still contributes the identity to the outer merge; with no chunks there
are no merges at all. The result `finish` runs once on the combined
state, never on individual chunks. Both levels fold left-to-right.

The checker checks callback types, not algebraic laws. A sensible
mergeable summary uses a lawful identity and merge, but the library
does not assume that arbitrary callbacks satisfy those laws. It does
not promise identical results, diagnostics, resource consumption or
evaluation order under alternative chunk boundaries. There is no
automatic chunking, parallelism or reassociation.
