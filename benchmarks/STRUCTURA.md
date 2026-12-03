# 0.92.07 Structura: ordered record layouts

An authored or reconstructed structural record stores its values in a
checked, leased buffer and its labels in a separate ordered layout. A small
execution-local direct-mapped cache holds at most 32 weak layout identities,
not values or name storage. The key is a hash plus exact ordered label
comparison. Collisions can displace a cache entry but cannot change field
order or correctness. Nested host runs cannot borrow one another's leases.
A layout's label-slot capacity and UTF-8 payload are reserved once; the
reservation follows its last owning record alias. Every value buffer keeps
its independent slot reservation. Both admissions precede initializer
execution.

After independent HIR admission, closed record projection sites carry a
candidate slot. The evaluator checks the actual label at that slot before
using it; reordered but type-equivalent rows take the ordinary field search,
as do open or otherwise unknown layouts. Reified closed projections use the
same check. Nothing changes record equality, observable field order, authored
effect order, or the checked table schema. The positional optimization is
indexed in the number of fields; it still compares the single expected label.

Some native/external producers still emit an already owned named fallback
buffer. They retain the existing allocation and codec accounting contracts.
In particular this does not redesign table column storage or row
materialization, JSON/Arrow/Parquet decoders, or dictionary keys. A cache miss
can create another layout with the same labels; reuse is bounded and not a
global canonical-label registry. The layout cache has no strong owners and
does not keep source strings, values or reservations alive.

## Reproduce a measurement

Build the checked baseline and the candidate with the same Rust toolchain;
then apply the Memoria paired corpus to both binaries:

```sh
python3 -B benchmarks/memoria_ii.py ./candidate --baseline ./baseline --items 512 --runs 3
python3 -B benchmarks/memoria_ii.py ./candidate --baseline ./baseline --items 512 --runs 3 --reference
```

Both commands check workload results before profiling. Compare the
`repeated-records` row's work, tracked peak and cumulative leased bytes;
these are not complete process heap or throughput measurements.
`layout_record_field_bytes` includes labels in a named fallback field slot.
`layout_packed_record_field_bytes` describes just the candidate value slot in
a record with a separate layout. The one shared layout and its labels remain
accounted for separately.

### Measured control

With the parent Signatura control and the Structura build on Linux x86-64
(Rust 1.85, debug profile, 512 items), the three-field `repeated-records`
workload produced the same checked sum and work cost in both execution
policies:

| Metric | Signatura | Structura |
|---|---:|---:|
| Logical work units | 5,139 | 5,139 |
| Peak tracked bytes | 155,708 | 124,026 |
| Cumulative leased bytes | 329,496 | 297,814 |
| Generic value slot, bytes | 48 | 48 |
| Retained bytes saved by sharing one layout across 512 records | — | 31,682 |

The saved bytes are exactly `511 × (3 × 16 + 3 + 6 + 5)`, i.e. duplicate
label handles for `key`, `amount` and `ready` plus their UTF-8 payloads.
The peak reduction is 20.3% for this workload. This does not include
allocator headers, cache metadata, compilation memory or process RSS.
No elapsed-time improvement is inferred from this sample.
