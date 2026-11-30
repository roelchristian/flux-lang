# Source-defined ordered traversal

`tree.flx` declares a nominal traversal method. Its ordered codec is reusable:
`ordered.traverse F SPLIT REBUILD SOURCE` gathers the payloads from `SPLIT`
once, applies the effect's native sequence traversal, then reconstructs
each successful result with `REBUILD`. The signatures retain the
source's constructor and fixed type arguments while allowing its payload
type to change.

`REBUILD` takes the original shape and the mapped sequence, returning a
value and the number of mapped positions it consumed. The helper rejects
a wrong mapped length before invoking the decoder and rejects a wrong
reported count afterwards. Both mismatches are fatal, not an Optional
absence or a Result failure in the traversed effect. The tree implementation
reports its actual final cursor. This is a checked count convention, not
a proof that arbitrary authored codecs are honest or preserve shape.

Absorbing branches never run the decoder, and no code in the helper
forces an action. On the action path, the input payloads are gathered
during construction, while callback invocations and successful
reconstruction are deferred to explicit forcing. Thus each force replays
the native action order. Native work, element and memory budgets still
apply; this codec stages all payloads and is not an incremental traversal.
