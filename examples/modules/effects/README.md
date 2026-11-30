# Source-level effect composition

Run `flux examples/modules/effects/composition-demo.flx` for the checked
`compose[F,G,A]` wrapper. Its value has the ordered nesting `F[G[A]]`.
`wrap` and `unwrap` retain that exact nesting. `map F VALUE` changes the
innermost payload, using the checked Functor operations of both contexts.
`pure VALUE` uses both Applicative injections; the expected wrapper type
selects the two contexts. None of these operations forces an action.

This module doesn't register a contextual instance for the wrapper, implicitly
choose an effect order, or define bind for arbitrary pairs of monads.
Use the separate `optional-transformer.flx` and `result-transformer.flx`
modules when you explicitly want absence or typed failure to short-circuit an
underlying monadic computation.

## Nominal OptionalT and ResultT

[Nominal transformers](nominal-transformers.flx) uses `optional_t` and
`result_t` to distinguish different policies in signatures. Their qualified
`wrap`, `unwrap`, `pure`, `lift`, `map`, `ap`, `bind`, and `recover`
reuse the suspension and short-circuiting rules of the corresponding
transparent modules. Only the underlying constructor supplies contextual
evidence. The wrappers themselves have no automatic contextual instances.

A ResultT recovery may change the error type. Wrapping or composing an
Action does not force it; explicitly unwrap and force the underlying
suspension. Each force repeats the effects.

## Nominal ReaderT, StateT, and WriterT

[Nominal environments](nominal-environments.flx) exercises reusable
environment and state computations and explicit Writer log selection.
ReaderT reuses the same environment for both stages of bind; StateT
passes the successful next state to the continuation. StateT over
Result returns the final state only on success. For a comparison with
the order that retains state on failure, see
[Reader and State order](reader-state-order.flx). Neither is a rollback
mechanism.

The WriterT witness chooses how logs combine, even for the same log
type; bind always combines the preceding log before the following log.
These wrappers use qualified operations, not registered instances.
The examples use named head literals for Action, Optional and Sequence;
a fixed-error Result head is inferred from the underlying computation.

## Parser-combinator specimen

Run `flux examples/modules/effects/parser-demo.flx`. ReaderT supplies an
immutable token sequence to a StateT parser whose one-based cursor advances
after each matched token. With Result outside the value/cursor pair, failure
returns no final cursor. `choose` tries its alternatives in authored order,
restarting the fallback from the caller's original input only on typed
failure. A fatal diagnostic never selects a fallback.

`keep` shows the other ordering with an explicit state pair: on failure,
its Result retains the same diagnostic while the cursor identifies the
first unconsumed token. Readers, state transitions and backtracking are
pure; only the demo's print actions perform effects. The specimen reads
a prefix of two tokens rather than requiring end of input.

## Bounded retry and explicit compensation

[Bounded retry](bounded-retry.flx) constructs suspended, replayable plans.
`retry EXTRA POLICY MAKE` calls `MAKE` with a one-based attempt number
only when forced. It always permits a first attempt and at most `EXTRA`
additional ones. `POLICY` sees the typed error only when another attempt
is available. Success, a policy rejection, or budget exhaustion returns
the original final outcome and preserves its provenance. Fatal diagnostics
are not caught, including cancellation and runtime resource limits.
`replay` uses the same suspension at each attempt. Each force starts over.
Retry neither validates idempotence nor reverses effects.

`compensate UNDO PRIMARY` runs the explicitly provided list of compensating
actions in reverse order on a typed failure of `PRIMARY`. The caller
must supply only appropriate compensations for effects that actually
completed. All typed compensation outcomes are retained in execution
order after the primary error, including the original failure payloads
and provenance. Success skips the list. Fatal diagnostics are not caught
and prevent remaining callbacks from executing. This is not automatic
rollback or an atomic transaction.
