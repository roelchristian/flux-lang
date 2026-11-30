# Grouped ordered summaries

Import `grouping.flx` as a relative source module alongside
`aggregation.flx`. The [example](grouping-demo.flx) groups a table by
city and sums each city's readings.

`group W KEY XS` takes an [aggregation witness](aggregation.md), a
key callback, and a sequence. The key type must satisfy Flux's checked
`hash` capability. Grouping uses `=:`: it evaluates the key callback
once per row in order, applies native key equivalence, and preserves
first-key appearance and the original row order within each group.
It then folds each completed group in that dictionary order and calls
the witness's finish once per group. An empty input yields an empty
dictionary without running the key, step, or finish callback.

`group_table W KEY TABLE` exposes the checked table's rows with `:#`
and applies the same contract. Its witness and key callback take the
actual row type, and its result is a dictionary rather than a table.

These adapters materialize groups before running any aggregation
callbacks. They are not streaming or parallel, do not merge states
from different groups, and do not change native statistical or numeric
rules. Key and aggregation callbacks retain ordinary error ordering;
fatal diagnostics propagate without recovery.
