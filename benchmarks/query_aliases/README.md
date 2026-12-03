# Same-frame deferred-query admission fixtures

These cases isolate a bounded subset of stored queries. The selected terminal
may follow independently checked immutable local reads to the same already
supported Source, Limit and primitive-record Reshape constructors. A
same-typed formal or a nonlocal value is not evidence that a plan has this
origin. Query storage, callback eligibility, native return ownership, and
the shape of the root continue to be separate decisions.

The proof follows at most 32 immutable reads separately from the existing
24-node plan bound. It changes neither query construction nor the runtime
request, callback, return and publication protocol.

| Case | Contract |
| --- | --- |
| `stored-repeat.flx` | Materialize one immutable plan twice, preserve the duplicate input's logical order without deduplication, and publish both results. |
| `stored-empty.flx` | Call a whole-table barrier once on the zero-row checked schema and publish an empty table whose original column is still accessible. |
| `stored-nested.flx` | Settle an inner query demand before the enclosing callback and terminal settle. |
| `stored-first-fault.flx` | A downstream zero limit must not hide the first authored callback failure or enter a later barrier. |
| `opaque-formal.flx` | Preserve reference semantics, but do not infer a verified producer from the formal's query type. |
| `opaque-returned.flx` | A returned query retains its captured gate for reference materialization, but success or type equality does not confer strict ownership. |

The empty fixture also distinguishes reference-owned table column projection
from the query terminal. Strict execution can be tested with only the
row view (`:# result`); `.id result` preserves the reference schema evidence
but independently blocks closed VM root ownership under the current
structural Tuple/Record-only projection rule.

Run the focused ownership and differential checks with:

```sh
cargo test --locked --features backend-audit --lib query_
```

These are not a B.09 or cutover qualification by themselves. Escaping,
returned and projected query values, Window's positional schema, ordered
row/key stages, and query profiling require separate evidence.
