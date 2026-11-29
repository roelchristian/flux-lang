# Aggregatio: ordered, composable aggregation

Run [the example](aggregation-demo.flx) with
`flux examples/modules/abstractiones/aggregation-demo.flx`. Import
`aggregation.flx` as a relative source module. An
`aggregation[~a, ~s, ~b]` explicitly supplies:

| Field | Type | Role |
| --- | --- | --- |
| `initial` | `~s` | State for an empty input |
| `step` | `~s -> ~a -> ~s` | Advance the state for one input |
| `finish` | `~s -> ~b` | Convert the final state to the output |

The witness is an ordinary checked record. Constructing it evaluates
its fields, including `initial`, but does not invoke its callbacks.
`run W SOURCE` folds in source order with `/:` and calls `finish` once
if folding completes. It accepts a source with checked Foldable evidence,
including sequences, optionals and the success side of results.
Absence and failed structural results yield no inputs; they neither
raise nor turn into inputs. The finish function still sees the initial
state for any empty source. Use `run_stream W STREAM` to consume a lazy
stream incrementally with `stream.foldwith` instead of collecting a
sequence. Both entry points use normal callback and work limits.

- `map F W` runs `F` once on `W`'s finished result.
- `contramap F W` transforms each consumed input once before its step.
- `filter KEEP W` evaluates the predicate once per consumed input and
  skips the underlying step when it is false.
- `product L R` traverses the source once, calling the left step before
  the right step for each input. The finish runs left before right and
  returns their results as a pair.

Callbacks are ordinary pure callable values. A callback may return an
already suspended action without executing it. Fatal diagnostics stop
the fold; the wrapper does not recover them or invoke later callbacks.
This is an ordered fold, not a claim that steps are associative or
mergeable. No rearrangement, regrouping, or parallel evaluation follows
from the witness.
