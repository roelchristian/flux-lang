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
