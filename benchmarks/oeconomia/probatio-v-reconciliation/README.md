# Probatio V: projection, reconciliation and settlement

This candidate pair crosses four implementation boundaries: a projected
equijoin into a stable sort; destructuring a shared-root projection bundle;
a flat keyed summary; and recoverable force/propagation within a suspended
settlement. The expanded control uses pre-stack operations. The canonical
candidate is not a substitute for the original Oeconomia II fixture or
its frozen report.

The hand-authored oracle enumerates the exact integer rows independently
of Flux. It verifies both join partners' duplicate occurrences, the
existing equality rule for absent Optional keys, omission of an unmatched
ledger row, stable ordering at equal dues and first-seen group order.
The four group net values are 11, 20, 20, and −30, yielding exact net 21.
The rejected settlement logs its attempt once and skips posting.

```sh
python3 -B benchmarks/oeconomia/probatio-v-reconciliation/oracle.py
python3 -B benchmarks/oeconomia/probatio-v-reconciliation/verify.py target/debug/flux
```

Both forms were checked on the combined 0.89 tree with the production
lexer and both execution policies. The existing Oeconomia II corpus
and its frozen totals are unchanged. The binding column uses the
existing authored-declaration metric, not the number of runtime values
introduced by destructuring. No wall-clock speedup is inferred.

## Integration gates

| Gate | Cases to compare | Required result |
|---|---|---|
| Lexing and layout | `.[...` vs `. [...`; `*=[.id]{...` vs spaced braces; `=:/[...]{...`; `|>(...`; `.. record` within a record vs ordinary range; `!^` vs `!^ =>`; braces and arrows inside comments and templates | No longest-match confusion, attachment survives formatting and old meanings remain or migrate explicitly |
| Refactoring | explicit callable vs tacit branch, first-class reference, module alias, shadowed selector/callee; tuple/record binding and tuple-valued callback | Same admitted arities, field order, root evaluated once |
| Static checks | closed empty join/group, missing fields, overlapping edits, duplicates from destructuring and spreads, mismatched replaced field type, forged HIR | Independent HIR rejection or equivalent declared output schema |
| Runtime traces | empty and duplicated relations, absent/unmatched rows, stable ties, late selector failure, optional path stops, action return vs force, successful and rejected settlement | Source and checked HIR agree with exact output, status and effects in both optimization policies |
| Resource boundaries | low element/work/byte/depth budgets, oversized attachment, cancellation, faults during edit callbacks or stage construction | No later callbacks or effects after earlier admission or failure; document changed cost rather than assuming equivalence |
| Formatting and migration | format twice, execute before and after, version-pinned old source with potentially ambiguous attachment and preserved code diagnostics | Stable format and exact checked equivalence; deliberately reject ambiguity |
| Density report | authored tokens/chars, nesting, bindings, phase and HIR measurements | Pin the verified revision, retain neutral/regressing results, publish no performance claims without timings and controls |

## Measured reconciliation control

| Phase | Tokens, expanded → compact | Token characters, expanded → compact | Bindings, expanded → compact |
| --- | ---: | ---: | ---: |
| Join and projection | 52 → 50 | 211 → 164 | 6 → 1 |
| Group summaries | 74 → 40 | 256 → 132 | 6 → 1 |
| Effect boundary | 76 → 74 | 192 → 189 | 5 → 5 |
| Entire script | 375 → 337 | 1,093 → 919 | 19 → 9 |

Nesting stays at 2. The compact spelling creates more checked HIR nodes
(185 → 216) and uses more logical work (651 → 688), while peak tracked
bytes are lower in both policies: 13,646 → 12,414 without optimization
and 10,916 → 8,479 with optimization. The comparison demonstrates
authored economy and output equivalence, not a general runtime win.
