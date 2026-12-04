# T.C.05: Verified stream callback tickets

This slice changes only explicit VM execution of native owned linear stream
collect. During the existing complete preflight of the live immutable plan,
retain the exact closed unary closure and its verified executable target for
up to two stages. A stage ticket belongs to one cursor. Its ordinal is derived
from the cursor's order, and the stage must still own the exact immutable plan
node before the ticket may be used. The original path handles other stages,
unverifiable callback descriptors, Preview, and other native terminal families.
No executable admission rule changed.

Each request still performs the normal application work charge and cancellation
check, checked lexical frame and slot admission, closure environment use, return
identity and stage checks, and single ordered cursor resume. Tickets neither
batch callbacks nor pre-evaluate a callback. They do not carry effect authority.
The same native return envelope retains its previous tracked-byte charge: owned
collect has no general source delivery, and reuses the space of its unreachable
delivery payload for the two tickets. A compile-time size check guards that
physical fit. No plans, reusable executable images or evaluator-global caches
retain tickets.

## Cheap-callback witnesses

The fixtures are the 8,000/64,000-element variants of Traversatio V's already
owned inline `stream.take(limit, stream.map(plus, stream.takewhile(small, range)))`.
The predicate and mapper each perform a single cheap native scalar operation.
A strict local initializer keeps collection observable without a second
traversal, decimal accumulator, or large output in the timed route.

| Source | Complete callbacks and returns | Ticket binds and entries | Stream publications | Work units |
| --- | ---: | ---: | ---: | ---: |
| [8,000](callback-tickets/8000.local.flx) | 16,000 each | 2 / 16,000 | 1 | 112,023 |
| [64,000](callback-tickets/64000.local.flx) | 128,000 each | 2 / 128,000 | 1 | 896,023 |

The fixtures return exit 0 with empty stdout and stderr. Compare HIR, explicit
VM optimized and non-optimized, with the same default resource limits and
unchanged source on the baseline and candidate. Require zero reference
boundaries, HIR dispatches, root driver entries, fallback, and VM declines
in strict candidate audit. Instrumented runs must observe both ticket counts.
Do not infer a timing improvement from these counters.

The existing owned-linear tests exercise output/callback order, zero demand,
early predicate stop, authored fault provenance, cancellation/low-work cutoffs,
linked and captured callbacks, and nested stream return ownership. The paired
scale check additionally verifies that Preview and HIR never bind tickets.
