# Memoria III: bounded unary query scratch

This early B.18 micro-tranche changes only the scratch reservation for a
strict VM-owned query ticket. Preflight verifies the length of the immutable
unary chain within the existing admission cap and rejects inconsistent depth
metadata. The existing Source, Limit, Reshape and Window cohort still checks
callbacks in source-to-terminal order. The separate callback-free, named
Source/Limit/Distinct cohort requires an actual Distinct stage and uses the
same extent proof. Neither cohort admits new query operations. Only the VM
caller with the strict backend selects the compact reservation, and this
requires the proved ticket.
Preview may still own a cursor with the same callback proof, but retains the
original reservation. The reference cursor, including binary plans and
optimized filter/project, also retains its original reservation.

At proved depth `d`, descent can hold at most `d - 1` Execute entries and
one Enter. Source produces one value; each unary stage consumes that value
before publishing its replacement or suspending with an empty stack. A
callback return can therefore restore at most one value. Nested queries
have their own cursors and reservations. The existing cursor and return
protocol are unchanged; no query stage is replayed.

| Tracked scratch | Before | After (strict unary) |
| --- | --- | --- |
| Visits | `2d` | `d` |
| Values | `d` | `1` |

The direct saving per opened strict ticket is
`d × size_of::<Visit>() + (d − 1) × size_of::<V>()` tracked bytes.
It changes physical memory headroom, not logical work, result publication,
or cancellation checkpoints. This is not a process RSS or throughput claim.

Suggested paired regression: compare the parent and the candidate using
`--backend hir|vm profile` under `FLUX_OPTIMIZE=0` and `1`. Include the
inline Window in `benchmarks/query_window/direct.flx`, its empty/failure
controls, and the nested demand in `benchmarks/nucleus_ii/ready-in-query.flx`.
Check exact outputs, first diagnostics, work, callback and terminal
publications and strict ownership before interpreting tracked allocation
counts. The new cursor unit tests directly check reservation deltas and
release across several depths and malformed metadata; the existing query
differential and cancellation tests exercise its traversal and resumption.
No release or platform performance threshold is established here.
