# 0.98.07 Exceptio: unwind a shared, already-recovered failure

This regression gate exercises a real mixed-engine path. The source creates
one typed failure, shares it, propagates one alias through a lexical boundary
and recovers it, then propagates the other alias out of the script. Only the
second path's two propagation spans may appear in the uncaught diagnostic.
Its origin and payload remain the original raise. The already-committed
console writes must survive exactly once, and the later print must not run.

A successful control differs only in the final escape, not in the first
raise or recovery. It requires a positive `vm_recover_selected` event and
executed scalar VM instructions when Registrum is enabled, with the same
output and logical work as the reference. A sweep across every fuel cap
until the uncaught failure checks first fault, exact diagnostic and committed
output under both engine and optimizer settings. The exact-bit guard inside
the recovery arm independently checks that a fatal diagnostic replaces
the handled typed error, preserving the operation's authored span.

An injected writer cancels when it accepts the recovered result, after the
previous line has flushed. The already-written bytes remain; there is no
line terminator, resume, typed escape or replay. A new execution of the
same prepared program must see fresh resource and cancellation state.

```sh
cargo test --locked --test data exceptio
```

This does not change execution or move propagation, host forcing, or
typed-boundary orchestration into bytecode. It is evidence for shared
failure ownership and the existing selected-arm handoff, not a complete
Exceptio implementation, a performance measurement or a cutover gate.
