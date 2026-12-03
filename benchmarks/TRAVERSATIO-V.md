# Traversatio V (0.99.10): native callback and demand baseline

Source audited: `7b255ddfad486af771f334ef22c262e8430f8760`.
This is a baseline for T.10, not a claim that the VM owns these callbacks.
The parity fixtures compare the reference evaluator and the current opt-in
selector, with and without speculative execution when applicable. Controlled
runs independently opt out of speculative execution.

## Audit: where Rust can re-enter user code

The common leaf is
[`Eval::finish_application`](../src/runtime/engine/application.rs):
`Next` and `Guarded` call `Eval::eval` for a checked body; `ShapeReturn`
runs that body and then checks its pending result obligation. A native
`apply_one`, `apply_unary`, `apply_checked`, `apply_dyadic`, or
`apply_curried_cells` does not itself prove that a callback is user code:
intrinsic/projection and admitted fast paths can return a checked value
synchronously. Classify the actual checked transition. For a dynamic user
callee, calling the common leaf from Rust retains a native stack bridge even
if the wrapper later finds a VM image for the body.

| Boundary | Current re-entry and state owner | Must preserve when yielding |
| --- | --- | --- |
| Ordered Optional, Result, sequence applicative, dense and single-cell traversal | [`contexts.rs`](../src/stdlib/contexts.rs): `invoke`, `traverse_partial`, `sequence_product`, `traverse_single` and `traverse_dense` invoke through `apply_unary`. [`ordered.rs`](../src/runtime/engine/ordered.rs) wraps admitted nominal carriers or delegates to a registered source method. | Per-element charge before callback, exact shape/order, first absence/failure or empty alternative, full choices before Cartesian result admission. Do not conflate typed failure and fatal control or unwrap a nominal owner by tag alone. |
| Suspended ordered traversal | [`contexts.rs`](../src/runtime/engine/contexts.rs): `prepare_traversal_child` invokes a callback at force time. Its checked result is a suspended child, then the action cursor forces it; `Gather::accept/next` owns the retained prefix and frame marks. | Construction inert; per child callback result before its force; typed stop before next child; cleanup before retire, live authority and cancellation at force time. Integrate T.09's cursor, rather than implementing a second one. |
| Eager map, filter, key, cell and aggregation callbacks | [`primitives.rs`](../src/runtime/engine/primitives.rs), [`collections.rs`](../src/stdlib/collections.rs), [`reduce.rs`](../src/stdlib/reduce.rs), [`traversal.rs`](../src/runtime/traversal.rs), [`array/mod.rs`](../src/runtime/array/mod.rs), [`array/sequence.rs`](../src/runtime/array/sequence.rs), [`tensor/{rank,reduce,contract}.rs`](../src/runtime/array/tensor) use the shared checked application leaf. `dictionary.rs` and record edits have corresponding one-value or per-item bridges. | Existing stage barriers and ordering: e.g. map a contraction cell completely before reducing it, validate required shapes or keys where they are checked now, and retain dyadic prefix checkpoints before extracting the next operand where specified. T.08 owns strict sequence fold and scan, not the lazy stream variants. |
| Linear stream cursor | [`streams.rs`](../src/stdlib/streams.rs): `Cursor::source_value` invokes unfold/iterate, `Cursor::pull` invokes map/filter/takewhile/scan; `StreamFold` runs a separate terminal reducer. | A demanded Iterate seed needs no callback. Unfold consumes one input state, merges a returned tuple or terminates on absence, and does not retry a fault. A pending downstream scan seed can publish before any upstream pull. Zero/exhausted take closes only its upstream portion; downstream batches still drain, and filter/takewhile differ on false. Preserve existing stage/open charges even when no element is pulled. |
| Composed stream graph | [`stream_composition.rs`](../src/stdlib/stream_composition.rs): `Reader::next` chooses a linear or graph cursor; `Graph::next` advances merge branches or invokes a FlatMap callback before opening the returned child. | Bind the continuation to the exact reader row and stage, including a generation if reusing cursor slots. Do not reopen a live child or use a sibling's return. Zip/concat/interleave have distinct left/right demand policies; FlatMap drains the selected child before the next source element. Restart with independent cursor state on a new terminal. |
| Deferred query plan and whole-table callback | [`Query::materialize`](../src/runtime/relational/query/mod.rs) owns an explicit postorder stack. Project/Filter/Sort/Join/Aggregate delegate to eager implementations; [`barriers.rs`](../src/runtime/relational/query/barriers.rs) invokes whole-table Reshape/Window callbacks. | Preserve left child before right, complete upstream stage before downstream callback or limit, single publication. A zero limit is not permission to suppress an upstream failure. Native `column::push_filter` can avoid callbacks only with its existing proof; a declined proof must not repeat already consumed inputs. |
| Deferred and eager relational row callbacks | [`relations.rs`](../src/stdlib/relations.rs) transforms rows; [`joins.rs`](../src/stdlib/joins.rs) extracts checked keys; [`grouping.rs`](../src/runtime/relational/grouping.rs), [native grouping](../src/runtime/relational/grouping/native.rs), [`window.rs`](../src/runtime/relational/window.rs) and ordering share eager selectors and summaries. | Keep logical row/key order, admitted projection shortcuts, stable ties, summary grouping order, and callbacks before dependent arithmetic. Ordered comparisons and verified column access need not yield. |
| Other callback-bearing native libraries | [`combinators.rs`](../src/stdlib/combinators.rs), [data-backed folds](../src/stdlib/data_exchange/stream.rs), bootstrap and numerical callbacks have shared application or action-cursor edges. Native paths must be considered transitively when enabling an operation, not merely by the surface family. | These are a reachability boundary for T.10/T.11. They are not covered by the core traversal fixtures, and must not be counted as no-fallback coverage until independently demonstrated. |

In particular, the [Nucleus allowlist](../src/compiler/hir/kernel_call.rs)
already admits `QueryMaterialize` and `StreamCollect` as native sites
for certain whole-value register types. `Callee::Native` records actual
entry to the native operation, not ownership of the work after an arbitrary
stored plan or callback has been reached. Do not treat these counters or a
zero `eval_kind` count as evidence of zero `Eval::eval` entry.

## Dependency and acceptance boundaries

1. **T.04–06:** use the existing admitted callable/evidence layout and
   effect/shape/failure contracts for callback application. Return to the
   yielded continuation only *after* checks the ordinary application would
   have performed. Caller cleanup and a lexical typed failure must not
   become a spurious successful value.
2. **T.08–09 / Reditus:** reuse the shared checked continuation protocol
   for user returns and action-owned callbacks. A native request needs its
   exact typed operand/resume expectation, authored provenance and owned
   state (including reservations/frame marks). On fatal or cancellation,
   drop abandoned native state and never replay the callback or re-enter HIR.
   Reditus binds a checked register return to its original call/force owner.
   A yielded native callback needs an independently checked native resume
   destination alongside those return kinds, not an invented register or
   synthetic instruction address that bypasses that ownership check.
3. **T.10:** consume demand one transition at a time. Observe actual
   requests, verified activation entry, matching return, and publication or
   stop at the native driver. Apply the tripwire at `Eval::eval` for a
   claimed cohort, independent of the selected result or audit sidecar.
   Coverage must include dynamic/indirect closures and recursive re-entry;
   a direct non-recursive callback can be an initial witness, not the gate.
4. **T.11:** only promote callback-bearing native operations with an
   admitted protocol or an independently verified no-callback plan. Keep
   callback-free column/packed kernels, with unchanged charge/poll contracts.

Do not add a second VM or alter the public backend selector in T.10. The
reference execution path remains a semantic oracle until the all-ingress
cutover gate.

## Narrow FlatMap staging

A FlatMap parent now prepares an owned callback packet when its outer child
returns an element. The packet moves that element and keeps the original
immutable plan, callback and checked signature together. The existing graph
loop still invokes it synchronously through the same unary bridge, then
validates and opens the inner plan at the same point. It neither enqueues a
callback nor publishes the inner cursor before the existing depth and
opening checks. Staging introduces no backing-storage reservation and no
additional logical charge or cancellation checkpoint.

The packet owns no resume authority. The current graph row/route remains
local to the synchronous loop, and may use recycled slots. T.10 still needs
verified row/stage ownership and a typed return into that graph under the
shared VM driver before execution can actually suspend across user code.

## First owned stream cohort

The verified linear cohort owns an authored `stream.collect` over an inline
primitive plan. The plan may use `range`, `from`, and `repeat` sources;
`take` and `drop`; and `map`, `filter`, and `takewhile` with statically
identified, unbound unary scalar callables in the same image. Scalar
captures are eligible when their ordinary callable layout is verified.
Stored plans, dynamic source branches, unfold/iterate, scan, windows,
merges and dependent generators are outside this VM claim.

The verifier derives the source tree, callback edges, and exact terminal
destination from admitted HIR and the caller's own Finish instruction.
After evaluating operands, the machine validates all immutable stage
descriptors before opening the reader. Each callback returns on the same
ordered stack as calls, seeded reductions, and forces. The return
consumes the owned reader token and either resumes its precise stage or
publishes the completed sequence once. A callback failure, resource
fault, or cancellation cannot resume the cursor or replay its input.
The reference driver uses the same stage transitions but resolves each
callback synchronously.

```sh
cargo test --locked --lib stream_
cargo test --locked --test data traversatio_v_baseline
FLUX_REGISTRUM=1 FLUX_EXECUTION_METRICS=1 FLUX_MACHINA_METRICS=1 \
    cargo run --locked -- phases benchmarks/traversatio_v/owned-linear.flx
```

The linear fixture exits with 234. On the owned route it performs one
stream collect, seven callback entries and returns, and one publication,
followed by one seeded fold publication in the same machine. At demand
zero it enters no callback; at demand two it enters four. Independent
tests reject swapped callback owners, a foreign terminal origin, a
downgrade to the guarded native terminal, and a wrong Finish destination.
Tests also compare exact first-failure, logical-work and deterministic
cancellation cutoffs and exercise a captured mapper and genuinely
nested stream and fold returns (three collect publications, four callback
returns, three fold publications, one machine). The development counters
record the actual transitions; the strict test guard independently
rejects any reference evaluator entry from that machine.

## Nested query, stream, and fold ownership

A narrowly verified query terminal owns inline plans consisting of a
closed plain-record source, query limits, and whole-table reshapes by
source-identified unbound unary callables. The whole upstream barrier
runs before a downstream limit, even at zero. Opaque, stored, row-based,
grouping, joining, and window callback paths have no such ownership claim.

The fixture `benchmarks/traversatio_v/query-nested-stream.flx` parks a
query reshape callback beneath an owned stream collect and a seeded
fold. The opt-in route uses one machine, one query callback entry/return,
two stream callback entries/returns, and one publication for each
terminal, without reference evaluator re-entry from that machine. A
failing variant preserves the authored inner failure ahead of the
query's zero-row limit; tests compare exact work faults, cancellation
polls, and ordered output.

## Strict Optional and Result sequence traversal

The same return owner handles concrete Optional and Result `@>/` over
strict primitive sequences with known unbound unary callbacks. The
ordinary combinator tick precedes demand. Each leaf is charged before
its callback. A successful value admits one more output slot; absence
or a typed error discards the prefix and does not demand a suffix. Fatal
faults and cancellation remain failures, not Optional or Result values.

The `owned-contextual.flx` fixture covers empty, complete, and early-stop
runs for both carriers. An independent verifier rejects mismatched
callbacks, carrier operations, source origins, and publication slots.
The ownership claim excludes abstract evidence, opaque callables,
dense/nominal sources, and all action traversal.

This is not full Traversatio V or cutover evidence. General deferred
queries, general contextual traversals, and other stream/native callback
owners remain outside the claim. HIR stays the production default.

## Reproduce the semantic baseline

```sh
cargo test --locked --test data traversatio_v_baseline
```

- Interleave two separately fallible readers. Zero demand is empty, two
  fresh terminals see the same first three items, and demand four fails
  specifically on the right reader. One requested overlapping window must
  not demand a fourth item.
- A dependent generator drains its current inner child. Zero demand does not
  invoke it and repeated two-element demand opens fresh readers. Its second
  outer item fails only when called for, with parity across 124 work cutoffs.
- An Optional traversal returns `?0` before a later callback can fail;
  placing the fatal callback earlier instead raises at that authored site.
- A downstream query filter's first row has a fault, but the upstream
  project's second row takes precedence even when the downstream limit is
  zero. Compare complete diagnostics and ordered stdout under 80 logical
  work cutoffs as well as at the default budget.
- Construct one action traversal and force it twice. Each force starts with
  a fresh ordered effect sequence.
- An injected output sink cancels deterministically at the first leaf in an
  action traversal. Its pre-existing effects remain, the next callback
  cannot proceed, and the fatal diagnostic is unchanged in opt-in mode.

These fixtures capture results, failure/effect order and logical work, not
all native return identities. The actual T.10 implementation must add
positive ownership and negative fallback witnesses for each promoted path.
