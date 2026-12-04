# Deferred-query admission fixtures

These cases isolate a bounded subset of stored queries. The selected terminal
may follow independently checked immutable local reads to the same already
supported Source, Limit and primitive-record Reshape constructors. A
same-typed formal or a nonlocal value is not evidence that a plan has this
origin. Query storage, callback eligibility, native return ownership, and
the shape of the root continue to be separate decisions.

The same-frame proof follows at most 32 immutable reads separately from the
existing 24-node plan bound. Strict composed execution also recognizes the
exact saturated call of a closed two-formal `(z, Table)` donor whose sole
lexical callback is used by a `Limit(Reshape(callback, Source(formal)))`
return. A verified returned terminal checks the one live callback against
the specific independently admitted function on each demand. The authored
call, its captures, and the demand/publication order are unchanged. Preview
keeps its earlier ownership boundary. The strict lane also admits exact
callback-free Source/Limit/Distinct chains over closed named primitive rows;
Distinct shares the original stable row-set kernel and keeps the input layout.

| Case | Contract |
| --- | --- |
| `stored-repeat.flx` | Materialize one immutable plan twice, preserve the duplicate input's logical order without deduplication, and publish both results. |
| `stored-empty.flx` | Call a whole-table barrier once on the zero-row checked schema and publish an empty table whose original column is still accessible. |
| `stored-nested.flx` | Settle an inner query demand before the enclosing callback and terminal settle. |
| `stored-first-fault.flx` | A downstream zero limit must not hide the first authored callback failure or enter a later barrier. |
| `opaque-formal.flx` | Preserve reference semantics, but do not infer a verified producer from the formal's query type. |
| `opaque-returned.flx` | The retained historical boundary fixture now has a strict proof for its named donor; its deferred callback keeps the exact gate after the donor returns. |
| `returned-capture-isolation.flx` | Two outstanding plans use different captures of the same callback body. The first publishes normally; the second fails at its own callback, after one `between` output. |
| `owned-distinct.flx` | Repeated demands preserve first occurrence and decimal representation; moving Limit across Distinct changes the result as authored, and a zero-row stage stays empty. |
| `opaque-relay.flx` | Routing the same proven plan through an unrelated identity function with the same schema is not proof of its returned origin; strict VM refuses before `before`. |

The empty fixture also distinguishes reference-owned table column projection
from the query terminal. Strict execution can be tested with only the
row view (`:# result`); `.id result` preserves the reference schema evidence
but independently blocks closed VM root ownership under the current
structural Tuple/Record-only projection rule.

Run the focused ownership and differential checks with:

```sh
cargo test --locked --features backend-audit --lib query_
```

These witnesses do not qualify all of B.09 or authorize cutover. General
escaping and returned plans, projected query values, ordered row/key stages,
and query profiling require separate evidence. The positional Window cohort
is tracked independently in `../query_window/`.
