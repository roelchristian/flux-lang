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
