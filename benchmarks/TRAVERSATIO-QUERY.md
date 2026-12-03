# Traversatio V: deferred query demand boundary

`runtime/relational/query/demand.rs` owns the materialization task stack,
value stack and their original reservations. The reference driver now
consumes the same move-only Reshape and Window requests synchronously.
There is no separate evaluator. The exact inline Source/Limit/Reshape
cohort additionally enters the existing VM and owns its callback returns
on the shared native demand stack.

Ordinary materialization keeps its postorder traversal and visits a shared
plan independently at every authored occurrence. It admits both scratch
reservations before the first source tick, finishes a join's left input
before its right input, and applies a downstream limit only after the
upstream stage has completed. The existing proved filter/project path and
its no-replay decline are unchanged. Whole-table callbacks still take one
already-complete table, and their result is checked and assembled before the
next stage. Reshape preserves the returned field order; Window preserves
length, pairing order, empty schema and resource checks.

## Narrow scheduler seam

The executable verifier rederives the authored inline query expression,
the callback's exact closed declaration and destination register, and the
owned terminal's Finish. The first VM cohort requires primitive-record
table slots and unsaturated unary callbacks with verified bodies. Window
and opaque or stored plans still materialize through checked reference
execution. The [owned fixture](traversatio_v/query-owned.flx) exercises a
local callable that closes over its caller's gate, including the fault
precedence case before the downstream limit.

A strict caller supplies a proof function to `Ticket::prepare`. The resulting
ticket is separate from `open`: preflight has no row demand, task allocation,
cancellation poll, or user execution. It examines at most 24 stages, admits
Source, Limit and closed Reshape/Window plans, and requests exact callback
proofs from upstream to downstream. Other row, group, sort and join stages
decline before opening; even a zero limit does not waive their checks.
An unproved dynamic callback still belongs to the reference path.

`Cursor::step` yields the authored callback, checked unary type, argument
and provenance alongside one pending query cursor. The scheduler must put
that cursor on its existing, independently verified native return stack
and settle the ordinary callable lease and any return guards before
`Pending::accept`. The token consumes one result and moves on; on fatal
failure or cancellation, drop it without starting another stage or replaying
already completed input. The query API does not verify the outer call site's
register destination or claim ownership of a callback body.

The preflight-pointer and exact row type checks are deliberately conservative.
A later cohort may independently authorize a row operation or additional
proof without broadening the current reference path or changing the default
backend.

```sh
cargo test --locked --features backend-audit --lib relational::query
```
