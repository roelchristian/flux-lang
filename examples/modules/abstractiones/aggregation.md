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

## Bounded external batches

`run_arrow W PATH LIMIT` builds a suspended, typed-fallible aggregate over
an Arrow IPC **stream** with one column named `item`, using the witness's
checked item type. That type must be representable by the existing Arrow
codec. The same initial state, ordered step and finish are used; the
adapter folds at most LIMIT rows, not at most LIMIT batches. It does no
file I/O at construction. At zero demand it does not open the path even
when forced, but still finishes the initial state. Other executions start
at the beginning every time.

The current batch is admitted and decoded before its callback. A stop in
the middle of a batch does not undo that decoding or reduce its wire
charge, but it never steps an unused row and does not read the next frame.
An exhausted input with unused demand validates the stream terminator.
Demanded format and I/O errors are typed; host limits and cancellation
are still fatal. The finish runs once only on successful completion.
Tracked accounting, opening limits, and both per-batch and cumulative
codec row limits still apply. The row limit also counts decoded but
unselected rows in the final frame.
Bounded demand does not imply bounded state for an arbitrary witness.

The [settlement specimen](../../../tests/fixtures/effects/settlement.flx)
uses one order-sensitive witness over an eager sequence, lazy stream,
and external batches. The Rust test generates actual stream frames.
It checks different partitioning, mid-batch stopping, zero demand,
replay, a corrupt undemanded suffix, and a fatal input-byte cap.
This is not an external query scan, out-of-core sort/join, or Parquet
streaming implementation.
