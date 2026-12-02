# Intercessio I: typed action finalization

The [source module](finalization.flx) supplies two suspended combinators:

| Expression | Contract |
| --- | --- |
| `ensure PRIMARY CLEANUP` | Force the primary action, then the cleanup action once after either typed outcome. |
| `on_error HANDLER PRIMARY` | Force the primary action. On typed failure only, pass the original payload to the handler and force the cleanup action it returns. |

The primary action has type `!(a^e)` and the cleanup action has type
`!(()^c)`. Both combinators return `!(a^finalization_error[e,c])`.
Arguments are evaluated normally to obtain actions or handlers; constructing
either resulting action performs no effects. Each force repeats the sequence.

| Primary | Cleanup (when run) | Final result |
| --- | --- | --- |
| Success | Success or not requested | Original successful payload |
| Typed failure | Success | `primary_failed` with the original payload and failure origin |
| Success | Typed failure | `cleanup_failed` with the cleanup payload and failure origin |
| Typed failure | Typed failure | `both_failed` with the original primary payload and origin, and the original cleanup Result, including its origin |

A fatal diagnostic from the primary skips user cleanup. A fatal diagnostic
from cleanup is still fatal, even if the primary returned a typed failure.
These combinators have no special budget or cancellation bypass. They do
not acquire native handles, guarantee user code will run after cancellation
or exhaustion, or roll back external effects. Native scoped resource
release remains the responsibility of the host.

Run the [finalization demo](finalization-demo.flx) to see dual failure and
replay.

## Ordinary acquired tokens

`bracket ACQUIRE USE RELEASE`, provided by [bracket.flx](bracket.flx),
orders three actions without running them at construction.
Acquisition has type `!(r^x)`; the callbacks have types
`r -> !(a^e)` and `r -> !(()^c)`. The result is
`!(a^bracket_error[x,e,c])`.

A typed acquisition failure retains its origin, carries the
`acquisition_failed` discriminator, and skips both callbacks. On
successful acquisition, the use callback is called and its action run
before the release callback is called. Release runs once after either
typed outcome of use; errors carry `after_acquisition` with the
finalization detail above. Fatal control is not a typed outcome and
does not cause a Flux release callback to run. Each force repeats
acquisition and creates a new obligation, independent of previous runs.

This library works with ordinary Flux tokens. It does not promise
non-escape, affine borrowing, or native cleanup after fatal control.
Do not use it as a substitute for a host-owned resource scope.
The [bracket demo](bracket-demo.flx) shows typed error precedence and replay.

## Dependent pairs of acquisitions

For a reusable chain of dependent resources, use
[composable acquisitions](acquisition.md). Its `bind` composes acquisition
plans with a flat release list and shared error domains, avoiding nested
host action bridges. The helpers below retain their existing signatures
and nested error representation.

`bracket_pair OPEN_OUTER OPEN_INNER USE CLOSE_INNER CLOSE_OUTER` constructs
one suspended action. A successful first acquisition supplies the outer
token to the inner factory. Use receives both tokens. On an ordinary typed
outcome, the inner token is released before the outer token, once each.
A typed inner acquisition failure closes only the outer token; a typed
outer acquisition failure closes neither. The nested `bracket_error`
keeps the failing leg and each cleanup outcome distinguishable.

The [pair example](bracket-pair-demo.flx) shows normal use and simultaneous
typed use and cleanup failures. The same settlement rules as `bracket`
apply; the explicit stage sequence avoids nesting host action bridges
for each leg. The pure `settle` helper combines two already produced
Results without running either action or changing their error provenance.

The pair can participate in `retry` with an explicit, finite policy that
selects the relevant typed failure. The policy must account for already
completed external effects. Nothing here implies rollback, synchronous
preemption, ownership of arbitrary tokens, or user finalizers after fatal
control. Host-owned scoped readers still release on fatal unwinding;
the host test verifies this separately from source cleanup callbacks.
