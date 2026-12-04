# Strict VM: immutable local stream aliases

The strict action image admits a scalar linear collect whose successful
operand read resolves through at most 32 immutable bindings in their
authoritative current frames. Each alias preserves the exact checked stream
type. The existing inline stage budget is independent. The first stored cohort
has at most one deferred unary callback; its exact image-local owner is also
an edge from the consumer. The live immutable plan must agree before a cursor
opens, even at zero demand. Two reads of one plan open independent cursors.

Only explicit VM selects this extra admission. The language default and
Preview claims do not change. In particular an eager global, a returned,
captured or formal stream, an opaque native generator, or a stored chain with
two deferred callback stages does not receive a local proof. A drop staged
over an alias (`stream.drop count saved`) is also outside this cohort.
This is not
qualification of the global/formal opaque-collect workload.

`local-alias.flx` checks replay, prefix demand and three callback returns
across two collects. `local-nested.flx` checks three publications and four
callback returns across nested same-image demands. The regression tests also
compare authored diagnostics, logical work boundaries and cancellation, and
reject changed consumer targets or terminal downgrade during verification.
A matched effectful pair checks that explicit VM refuses a second deferred
callback before the first print, not just at terminal demand.

## Named consumer with sealed, local suppliers

`local-formal.flx` passes two immutable plans through direct saturated
calls to one named unary recipient whose entire body collects its sole
stream argument. All supplier slots must resolve independently to checked
same-frame producers, with either no deferred callback or the same sole
image-local callback body. Another supplier, an escaping recipient, eager
or imported bindings, and general deferred/cross-image plans do not acquire
ownership. This cohort shares the same cursor and return continuations.

## One inert eager publication

Explicit VM also has a startup-only proof for the frozen `opaque.flx` and
`opaque-min.flx` pattern: exactly one eager root value, a scalar sequence
converted by `stream.from` and mapped by one closed named unary callback
from an earlier installed root slot. The verified startup publishes the
immutable plan without opening its cursor. The action-side verifier binds
the single published lexical slot to the existing closed formal collector;
it resolves the callback body in the consuming image, not the startup
image. The legacy Preview probe and default selection are unchanged.

Computed or anonymous producers, nested stream carriers, extra stages,
eager terminals and multiple eager declarations are outside this cohort.

## One captured stream in a nonescaping scoped collector

`scoped-captured.flx` exercises a named unary consumer whose whole body
collects the exact immutable plan published in its own defining ordinary
block. The sole authored ingress is the block's direct saturated tail call,
after publication. The existing linked capture lease and verified read are
used; neither the plan nor the callable escapes. Direct invocation from a
different scope, forwarding, reification, multiple ingress sites, a second
deferred callback and stored returned factories remain outside this cohort.
Two activations verify that captured values do not alias another invocation.

## Direct return into a sealed collector formal

`returned-formal.flx` passes the result of one closed, root-named unary
factory directly to the named collector. The producer's exact ordinary call
and returned expression are checked separately from the consumer transfer.
The factory returns an inline scalar plan with at most one deferred unary
root-named callback, and the consumer's existing cursor verifies its live
image-local owner before pulling. No returned stream is admitted merely because the
producer and consumer types agree.

The factory cannot escape, have other direct use sites, or return a plan via
a branch, stored alias, imported value or forwarding callable. A capturing
callback, a second factory or multiple deferred callbacks are outside this
cohort. The result is not a general
interprocedural query or stream provenance mechanism. Only explicit VM uses
the additional proof; Preview and the default selection remain unchanged.

## One local publication of a returned plan

`stored-return-formal.flx` adds one immutable slot between that same closed
factory and sealed collector. The independently admitted HIR identifies the
exact earlier publication and sole same-frame read. The executable verifier
checks the publication's slot and operand and the collector's lexical read.
Neither a same-typed slot nor a second supplier with the same callback can
substitute. Aliasing, escaping the stored value, and a second deferred
callback remain outside this bounded proof.

Construction and publication are inert: with a first-element callback
failure, the print after publication still executes, and the error is
observed only at collection. Tests compare authored diagnostics and logical
work boundaries in both optimization modes. Preview and the production
default are unchanged.

## One verified table initializer and a local returned plan

`composed-local-return.flx` combines the exact stored-return stream proof
with one independently verified eager table initializer. Its row schema is
closed and contains only primitive fields. The startup token names the
same admitted lexical layout and exact root import; it conveys no stream
or callback evidence. The stream plan still comes only from the known
factory, is stored in the root action or its immediate fallible body,
and has one authored same-frame read into the sealed collector.

The new path admits no other imported values, arbitrary local aliases,
captured plans, opaque demand or direct-return substitutes. It does not
change Preview or the production default. The independent verifier
rejects mismatched startup admissions, stored-slot substitutions and
attempts to downgrade the collector to a legacy native terminal.
