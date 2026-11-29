# Explicit algebra in Flux

These checked source modules expose ordinary, explicitly passed witnesses.
They do not install compiler instances or change the contracts of prelude
arithmetic or folds. Copy the modules with a project or import them through
a relative path.

## Monoid

Run `flux examples/modules/algebra/monoid-demo.flx`. A `semigroup[a]` carries a
binary `combine`; a `monoid[a]` also carries an `identity`. The witness selects
which operation to use. Integer sum and integer product are different values of
the same witness type. A sample combining callback and the neutral element are
both checked against that witness's payload type.

`reduce1 W XS` is the seedless left fold: empty input returns absence and a
singleton returns its element without calling `combine`. `reduce W XS`
begins at the witness's identity, returns it on empty input, and combines the
accumulator with each input in source order. `scan W XS` includes the identity
before writing each successive accumulation.

`writer[log, a]` holds a value and a log. The log is a pure value, not an
external write. `writer_pure` supplies an empty log from its chosen monoid;
`tell` supplies a log and a unit payload. `writer_map` changes only the
payload, and `writer_bind` invokes the continuation once and combines the
original log followed by the continuation's log.

`validation[e, a]` has constructors `valid` and `invalid`. `validate_map`
skips its callback on invalid input. `validate_ap` combines two already
evaluated validations. When both are invalid, it combines the function-side
error first with the argument-side error using an explicit semigroup. With just
one invalid input it preserves that error unchanged; with two valid inputs it
applies the function once. Strict argument evaluation is unchanged, and
neither fatal diagnostics nor failures of the combining operation are caught.
There is no accumulating bind.

A checked witness proves method types, not associativity, identity or closure
under resource bounds. Ordered evaluation is normative; user callbacks do not
authorize reassociation, parallelism, or exemption from execution limits.
