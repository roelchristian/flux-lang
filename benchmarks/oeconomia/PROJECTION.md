# Oeconomia II: joined-row projection experiment

The reconciliation workflow maps its ordered joined rows three times, to
extract account names, amounts due, and amounts paid. This experiment compares
the unchanged [three-map baseline](composite-reconciliation/canonical.flx)
with two spellings using existing canonical syntax. Inputs, sorting, variance
calculations, summary construction, and output are identical. The original
six-pair report and totals remain unchanged.

The [direct-path control](composite-reconciliation/projection-direct.flx)
uses collection projection without a callback:

```flux
names := .2.name ordered
due := .1.due ordered
paid := .1.paid ordered
```

The [table bundle](composite-reconciliation/projection-bundle.flx) selects
all three fields in one row projection and then extracts its named columns:

```flux
projected := #[.{.2.name, .1.due, .1.paid} ; ordered]
names := .name projected
due := .due projected
paid := .paid projected
```

The projection puns derive the output labels `name`, `due`, and `paid` from
the last named segment of each path. No new grammar, intrinsic, or optimizer
rule is introduced.

## Observations

The [generated source report](projection-report.md) uses the original corpus
definitions. Whole-source tokens are 250 for the baseline, 247 for direct
paths, and 260 for the table bundle. The join bridge alone uses 30, 27, and
40 tokens respectively; the bundle introduces one additional binding and
keeps delimiter depth at two.

Observed execution of these exact fixtures, using Rust 1.85.0 on repository
baseline `0958992` with the experiment added:

| Form | Logical work, generic / optimized | Tracked peak bytes, generic | Tracked peak bytes, optimized | Peak lexical frames |
|---|---:|---:|---:|---:|
| Three maps | 401 / 401 | 11826 | 11481 | 4 |
| Direct paths | 350 / 350 | 11826 | 11481 | 4 |
| Table bundle | 451 / 451 | 12830 | 11601 | 4 |

The table bundle is a valid expression of the projection, but this lowering
adds source and logical work. It constructs an intermediate table, and
subsequent column access can still traverse row-backed storage. One authored
row projection therefore does not establish one physical traversal. Direct
paths save three tokens and 51 work units in this fixture without changing
observed peak memory. These counters do not measure wall-clock speed, total
process memory, or scaling for other table sizes.

For this workload, prefer direct paths when removing the three explicit map
callbacks. Retain the bundle as a measured control. A future fused multi-column
projection would need evidence of reduced traversal and allocation costs;
this source rewrite does not provide that implementation.

## Semantic controls and reproduction

```sh
cargo test --locked --test examples oeconomia::projection -- --nocapture
cargo test --locked --test examples oeconomia -- --nocapture
python3 -B benchmarks/oeconomia/composite_oracle.py
```

The projection suite validates checked HIR and exact reference stdout under
both generic and optimized execution. It checks that every phase outside
`bridge-join` is byte-for-byte unchanged, and that phase token totals reconcile
with the whole source. Regenerate the source table with the
`projection_report_isolates_the_join_bridge` test, review its printed output,
then update `projection-report.md`. The existing observed-cost CSV prints
compiler observations, work, tracked peak bytes, and frames for each spelling;
timings and runtime counters are not source-report snapshots.

Additional fixtures use duplicate keys on both sides, seven ordered matches,
equal-due ties, unmatched rows, and typed empty inputs on either or both sides.
Explicit `[s]` and `[z]` annotations check the column types. The bundled
declaration must retain its closed named table schema, including when empty.
The existing Python oracle independently verifies the original reconciliation
stdout; the duplicate-key and empty cases have explicit reference outputs in
the Rust controls.

Equivalence here concerns total checked field selectors. The baseline
evaluates each column's map in turn; the table bundle evaluates the selectors
for each row in turn. Arbitrary callbacks that can fail or force effects would
require separate evaluation-order tests before admitting the same rewrite.
