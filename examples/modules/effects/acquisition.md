# Composable acquisitions

[acquisition.flx](acquisition.flx) builds dependent acquisitions with a
flat list of suspended release obligations. It uses the existing iterative
Action interpreter, so adding a resource does not nest another source
`bracket` or host action bridge. Run the [example](acquisition-demo.flx) to
see dependent acquisition, reverse release order, and replay.

## Interface

| Expression | Contract |
| --- | --- |
| `make OPEN CLOSE` | Construct an `acquisition[r,x,c]` from `OPEN: !(r^x)` and `CLOSE: r -> !(()^c)`. |
| `pure VALUE` | Supply a value without acquiring a resource or creating a release obligation. |
| `map F PLAN` | Transform the successful token, preserving its release obligations. |
| `bind NEXT PLAN` | Pass the successful token to a dependent acquisition; retain both sets of obligations. |
| `using CONSUME PLAN` | Acquire, run `CONSUME: r -> !(a^e)`, and release after either typed use outcome. Return `!(a^use_error[x,e,c])`. |

Acquisition and release error types `x` and `c` are fixed across a composed
plan. The token type may change at each bind, and the consumer error type
`e` is independent. For heterogeneous error domains, map each underlying
action's error into an explicit shared sum before passing it to `make`;
this records each resource's identity without recursively growing the
composition's error type. To retain an earlier token for later use, return
it alongside the new token with `map` inside the dependent factory.

The carrier contains a suspended acquisition Result whose successful
payload is the token and its release actions. Construction does not force
an action or call a dependent, mapping, use, or release callback. Normal
strict operand evaluation still applies when obtaining the original
actions and callbacks. Each explicit force of `using` starts acquisition
again and creates a fresh set of obligations; no result is memoized.

## Ordering and errors

Successful acquisitions register their release actions newest first.
Release factories are deferred until their turn to release, so acquiring
a token does not call its factory. A dependent acquisition failure skips
the consumer and releases only tokens which were successfully acquired.
After use, release runs once per successful acquisition in reverse order.
An ordinary typed cleanup failure does not stop later releases.

| Outcome | Error payload |
| --- | --- |
| Acquisition fails | `open_failed (acquisition_failed ERROR RESULTS)`; `RESULTS` contains the cleanup outcomes from all successfully acquired resources, in release order. |
| Use fails | `use_failed ERROR RESULTS`, retaining every cleanup outcome, including successful ones. |
| Use succeeds and cleanup fails | `close_failed RESULTS`, retaining the complete cleanup outcome sequence. |
| Use and all cleanup succeed | The original successful use payload. |

The outer failure retains the origin of the failed acquisition or use.
For cleanup-only failure it retains the first failing release's origin in
release order. Every cleanup entry is the original `()^c` Result, including
its own origin; simultaneous failures are never reduced to a single
cleanup payload. A failed acquisition's cleanup outcomes are accumulated
as outer bind stages unwind, without releasing any token twice.

## Execution limits

Acquisition composition and cleanup use ordinary `act.bind`, `act.map`,
and `act.collect`. Results remain data during cleanup, allowing the full
list to run after typed failure. There is no recursive tower of `ensure`
blocks and no new native operation or relaxed stack guard. The existing
logical continuation-depth, frame, collection, tracked-memory, work, I/O,
and cancellation limits still apply; arbitrarily deep static action plans
are not promised. Dynamically constructed chains must also fit those
limits, and the callback actions themselves may still nest host bridges.

Fatal diagnostics, cancellation, and exhausted budgets stop source
callbacks, including remaining releases. These are ordinary Flux tokens:
the module does not enforce non-escape or unique ownership, guarantee
cleanup after fatal control, or reverse external effects. Native handles
requiring unconditional release belong in a host-owned scope. The earlier
[bracket and pair helpers](finalization.md) retain their existing API and
error representation.
