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
