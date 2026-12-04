# T.B.09: bounded whole-table Window witnesses

These fixtures specify the bounded Window cohort, not general deferred-query
execution. The implemented scope is one direct Window in a closed plan
containing Source, Limit, and the already admitted Reshape. Use only monomorphic
`#closed-record -> [primitive]` callbacks with a verified executable body, and
return `#(closed-record, primitive)`. Retain the existing query stage budget.
A separate strict-only donor cohort accepts one exact Window over Source of
its donor's table formal, returned by a saturated call to a named declaration.
General returned plans, opaque formals, and additional query callbacks remain
out of scope.

| Fixture | Reference result | Intended strict test |
| --- | --- | --- |
| `direct.flx` | `#[({id := 3}, 30) ({id := 1}, 10) ({id := 2}, 20)]` | Original row order and positional score alignment; one callback and one publication |
| `empty.flx` | `#[]` | Empty rows and one whole-table callback; shared cursor separately checks schema |
| `empty-callback-fault.flx` | Division by zero at `// 1z gate` | Empty input must not bypass its callback |
| `length-fault.flx` | Length mismatch at `query.window` | A downstream Limit of zero cannot suppress a Window failure |
| `earlier-fault.flx` | Division by zero in the upstream Reshape | A later Window with mismatched score count cannot win |
| `opaque-returned.flx` | Same rows as `direct.flx` | Exact named donor now qualifies for strict Window demand; historical fixture name retained |
| `opaque-formal.flx`, `opaque-relay.flx` | Same rows as `direct.flx` | HIR succeeds but strict VM still refuses before any stdout |

Successful runs print `before`, the reported table and `after`. Reference faults
print only `before`. Reproduce with `FLUX_OPTIMIZE=0 flux --backend hir FILE`
and then with `FLUX_OPTIMIZE=1`. Check preview with `FLUX_REGISTRUM=1 flux FILE`
(no explicit backend selection). For the strict candidate, run the same inputs
with `--backend vm`. The opaque formal and same-schema relay must still refuse
before stdout; they do not establish where the returned Window came from.

On the pinned comparison CLI (SHA-256
`4b3e67ea997d733b211f6117e2841d40d024a50bb5462ad35b58e0d477f84b64`),
all seven fixtures passed checking and formatting checks. Explicit HIR, default,
and Preview matched stdout, stderr and status under both optimization policies.
Explicit VM refused all seven before stdout. HIR profiles reported 53 work units
for `direct` and 46 for `empty` under either policy. These are comparison-binary
observations, not results from a fresh build of the source under review.

## Implementation and qualification boundary

1. A verified startup import confines the Window register carriers to the
   strict composed action image, rather than ordinary islands or Preview. In
   `executable.rs`, `executable/lower.rs` and `executable/verify.rs`, admit the
   narrow Window callback and closed positional table/query as *register
   carriers* only in that lane. Check image type-table admission, callable
   parameters/results and frame registers against the same predicate. Do not
   expand the backend-neutral `native_whole_type`, global startup admission
   or renderer/column-projection contracts to get this fixture through.
2. In `executable/query_site.rs`, prove `Table<before> -> Seq<score>` and the
   exact positional result `Query<(before, score)>` (including the positional
   schema witness). Use existing lexical callback flow and independently
   reconstruct the specific arity-one owner, declared signature and lack of
   extra shape obligations. In the strict composed lane, a terminal may
   follow bounded same-frame aliases to a saturated monomorphic unary
   declaration whose sole local callback and returned Window are independently
   verified. The Window consumes Source of that donor's own table formal;
   authored code still executes the call, return, and loads. Reject opaque,
   non-local or conditional donor bodies. Allow Limit over this exact positional
   query through a source-bound, callback-free site in the strict lane;
   the old generic native Limit rejects the positional row.
3. In `scalar_vm/query_demand.rs`, validate that the live closure matches the
   verified Window site *before* constructing the plan with the existing
   kernel. During terminal preflight, admit the narrow Window signature as
   well as Reshape. For an exact returned donor, check exactly one live
   callback against the specific verified body on every materialization.
   Keep the existing QueryDemand stack, callback lease and
   Pending return packet. `query/demand.rs` already preflights barriers
   upstream-first and verifies the input/score/result equation;
   `query/barriers.rs` already retains the originating table and schema,
   checks cardinality at the Window span, and publishes after the same
   cancellation and work checkpoints. No new callback ABI or replay.
4. Compare HIR and strict VM stdout, errors and spans under both policies,
   including the first logical-budget and controlled-cancellation failure
   and empty output. The shared cursor unit test checks the actual positional schema. Assert zero reference
   entries/refusals/fallback, exact callback entry/return counts, and one
   publication only on terminal success. Independently mutate the origin,
   callback owner, result schema and operand/return site; reject each without
   executing. Repeat the Preview and opaque-plan negatives separately.

The register gate is shared by lowering, admission and verification, and the
existing native Limit gate is record-only. Widening only the query cursor would
not admit these programs. Broadening the shared register predicate
unconditionally would also introduce a new Preview cohort.

The tests are in `query_site.rs` and `scalar_vm/query_demand/tests.rs`.
Rust also checks the empty schema in the shared query cursor
(`whole_table_barriers_keep_window_alignment_and_empty_schema`).
