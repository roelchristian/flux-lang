# Observations and lawful rewrites

Equal mathematical results are not sufficient to replace one checked Flux
expression with another. Compare under the same entry point, inputs and
host grants, resource policy and controlled cancellation conditions.
Claims of equivalence must state which observations they preserve.

| Observation | What remains observable |
|---|---|
| Static contract | Types, shape, schema, constraints, lexical arity and operation evidence |
| Value | Constructors, payloads, ordering and any represented precision or scale exposed by later operations |
| Errors | Typed failure, absence and fatal diagnostics are distinct; preserve the first reached failure and its authored provenance |
| Demand and effects | Which stages, pulls, callbacks and actions run; the ordered, completed host-effect prefix |
| Logical charges | Admission and failure order at observable boundaries, not merely the final work total |
| Physical storage | Tracked allocation and retention can differ between equivalent layouts; a physical cap can admit one and reject another |

## Numeric and key equality

Numeric comparisons and hash keys equate decimal values that differ only
by scale and real positive and negative zero. This identifies keys; it
does not replace the representation of every value selected with that key.
Decimal scale still affects arithmetic, presentation and interchange.
For example, `* 1.0d 2.30d` renders as `2.300` and compares equal to
`2.30d`, but they encode to different JSON text.

Patterns check the structure of the value admitted by that pattern; their
bound payloads are not rewritten to canonical hash keys. A typed failure
does not turn an earlier fatal diagnostic into a recoverable value.

## Strictness and lawful transformations

- **Erasure** requires proving that the removed evaluation cannot affect
  value, faults, captures, demand or host effects. Preserve required
  logical charges. Multiplying a computed operand by zero does not
  make the operand unchosen; a conditional may skip its other branch.
- **Reordering** needs a proof that intermediate precision, shape and
  admission checks, callback order and failure priority all agree.
  Exact multiplication may be associative as arithmetic but not across
  an exact-bit cap: at six bits, `* (* 8z 8z) 0z` fails before the
  final product, whereas `* 8z (* 8z 0z)` returns zero.
- **Fusion** must retain ordered observable stages and logical work.
  If a specialized path cannot establish this, use the ordinary
  checked path. A tentative failure must not reorder the original
  stage's diagnostic or duplicate effects. Do not speculate across
  opaque callbacks, host actions, or strict materialization barriers.

Exact numeric and extent guards and wire-byte limits are not layout
choices. A storage improvement does not license a change to logical
admission, typed failure, or cancelability. Cancellation comparisons
use defined checkpoints or equivalent controlled host signals, not
wall-clock equality or the same machine-instruction count.

[Semantica regressions](../tests/language/semantica.rs) exercise
representation equality, strict resource failures, and the observable
prefix at each integer work cutoff of a bounded numerical candidate.
These finite tests complement the independent HIR validator and
reviewed eligibility rules; they do not prove arbitrary program
equivalence.
