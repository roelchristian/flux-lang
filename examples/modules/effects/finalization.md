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
