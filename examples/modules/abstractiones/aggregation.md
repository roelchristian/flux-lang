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

## Running and rolling sequence summaries

[Run the sequence example](running-demo.flx) to see both adapters.

- `scan W XS` uses the ordered, seeded scan. It includes the finished
  initial state first, then one finished result per input prefix. For
  empty input it returns a singleton containing the finished initial
  state. The scan materializes all states before mapping `finish` over
  them in order: a step diagnostic precedes every finish diagnostic.
- `window WIDTH W XS` folds each full, overlapping, unit-stride window
  from the same initial state. It runs the finish once per window and
  completes one window before starting the next. A positive width
  greater than the input length returns an empty result without
  invoking callbacks; a zero width is a fatal diagnostic. This uses
  the native sequence window operator's staging and resource rules.

These are ordinary sequence adapters. Finished results can be
suspensions but are not forced. Windows are recomputed, not updated by
subtraction or reassociation; this preserves authored arithmetic and
diagnostics. No bounded stream scan or rolling stream API is introduced.
