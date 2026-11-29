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

## Group, semiring, ring, and field

Run `flux examples/modules/algebra/ring-demo.flx`. A `group[a]` carries
combine, identity, and inverse. A `semiring[a]` carries separate addition
and multiplication with their zero and one. A `ring[a]` adds additive
negation by containing a semiring witness; a `field[a]` adds a partial
reciprocal by containing a ring witness. Explicit projections expose
a ring's semiring and additive group, a field's ring, or either of a
semiring's monoids without implicit instance selection.

Constructing a witness does not overload the built-in operations and
does not allow unchecked numeric promotion. Concrete witnesses cover
the natural and Boolean semirings, the integer ring, and the rational
field. Divide via the rational witness to get an optional exact result;
a zero divisor gives absence. This is separate from the built-in exact
division relation, and fatal diagnostics still propagate. The module
does not claim field laws for approximate reals or complex numbers.

`power W X N` starts at one and multiplies by X exactly N times in order,
without regrouping. It folds a lazy count, avoiding a recursive frame
chain or an allocated sequence of N inputs. `polynomial W X COEFFICIENTS` uses Horner's method:
it starts at zero, visits highest-degree coefficients first, and applies
`add (multiply ACC X) COEFFICIENT` at each step. An empty polynomial
returns the zero witness. Work and arithmetic limits still apply.
