# Type and evidence judgments

This account summarizes admission for the checked interpreter. The
[language reference](specification.md#types-and-inference) specifies the
surface spellings and supported operation families. These are separate
judgments; a proof in one does not stand in for a proof in another.

## Values and schemes

Write `Γ; Q ⊢ e : T` for a term with type `T` under lexical bindings
`Γ` and declared or admitted constraints `Q`. An invocation of a
scheme freshens its quantified type, row and constructor variables,
including their obligations. Checking a named declaration makes those
variables rigid instead. Substitution respects their kinds: it may
replace a type variable with a complete type, but a unary constructor
variable must have an admitted unary head. There is no implicit conversion
from an annotation, arbitrary type lambda, or higher-rank instantiation.

For a call, check each operand against its corresponding instantiated
domain and check the result against the codomain. The operand boundaries
come from lexical arity and roles, not this judgment. Only eligible
bindings generalize variables not free in their environment. Recursive
dependency groups are checked monomorphically inside the group. Rank-one
generalization does not quantify a captured monotype away.

## Contextual operations

Write `Q; I ⊢ M : C ⇝ w` for constructor `M` admitting capability
`C` with a selected witness `w` under declared requirements and lexical
instances `I`. A concrete head can resolve a built-in operation or
nominal instance. For an abstract head, checking records a constraint and
resolves its witness when the head is fixed. A Result head includes its
fixed error type; a nominal head retains the owner, designated payload
position and fixed parameters. Those parts cannot silently change within
one contextual operation.

For `@>/`, traverse the source in its admitted structural order and
use separate ordered traversal evidence for the effect. A Monad
qualification alone does not prove either role. Witness resolution
selects the checked operation; there is no runtime instance search.
Independent HIR admission validates the selected effect, source shape
category and callback signatures. It does not infer mathematical laws
from a user-provided witness.

## Dense shape refinements

Write `Γ ⊢ e : A ⊳ σ` for an array value type `A` and established
shape information `σ`. The checker can prove dimensions from known
constructors, inputs and admitted operations. When an argument is not
provably compatible, applicable input checks validate its dimensions
after operand evaluation and before entering the body. Unknown output
facts do not satisfy a statically required result refinement.

For direct dense `@>/` and `@//` with a concrete Optional or Result
effect, the reconstructed present or successful array has the source's
shape, even for a rank-zero or zero-volume array. The Result error
payload has no such implication; traversal may also return absence.
An opaque function or a general constructor is not a proof of a shape
under arbitrary wrappers. This rule does not generalize abstract dense
traversal, and does not prove cardinality facts about external data.

## Suspension and authority

Write `H ⊢ e ⇝ ⟨B,F⟩` for conservative checked-HIR host requirements
when building an expression and when forcing its resulting action.
A declared closed effect bound requires established host-free building
and a force bound contained in the declaration. An unknown effect
summary is not an empty one. Supported effect variables may stand for
the effect requirements of whole plain Action inputs to a known call;
they are not arbitrary rows under arbitrary nested types.

These requirements describe potential host operations. Actual authority
comes from the host at execution, not from an inferred type. Typed
failure is a value, distinct from a fatal diagnostic, and a later
failure does not reverse completed effects.

## Joint witness

[Checked batches](../examples/modules/algebra/checked-batch-demo.flx)
use one explicit semiring witness interface for integer and rational
dense data. The scalar stage preserves two symbolic extents and can
reject empty input with a typed error. A second declaration traverses
an abstract structure of dynamic array payloads under an abstract ordered
effect; it works with Sequence and Optional sources and with concrete
Result and result-aware Action effects. The array contents and shape
remain observable, but the combined generic interface does not pretend
to retain refinements inside every constructor. The example prints its
marker before forcing the actions, and the failure skips later items.
