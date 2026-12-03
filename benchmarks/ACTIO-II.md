# Actio II (0.99.07)

The opt-in VM can claim a complete plain lexical action image whose top-level
startup consists of callable shells and whose ordinary callable, capture and
suspension producers are all admitted. Within that cohort, suspension
construction is inert, action-valued and captured results may escape, and
nested ordinary forces and calls complete in one Reditus return order.
The exact result and independently admitted owner, lexical scope, operand
type, destination and continuation are checked before claiming the image.
The previously admitted fixed inline path remains available. The wider
image declines authored expression depth 48 or greater before claiming execution;
dynamic force depth keeps the reference policy.

- mixed.flx: one action captures another and forces it; this suspension
  calls an ordinary function before returning. Both action leases complete
  in order, producing exit status 17.
- returned-action.flx: the first force returns another captured suspended
  value without executing it; the second explicit force returns 21.
- depth-work.flx: a recursively constructed chain of 13 forced bodies
  returns 7. Reference tests compare authored failure spans under tight
  work and depth limits in both optimization modes.
- guarded-pid.flx: the existing independently checked host leaf retains
  current grant checks and cancellation before and after forcing; the
  embedding tests exercise grant, deny, and renewed denial on one plan.
- typed-return.flx: Exceptio settles a typed failure inside one action,
  then the parent action handles it. A later successful Result follows
  its own path, yielding exit status 21.

The strict tests reject recursive evaluator re-entry while the enrolled
machine runs and assert actual VM transitions and zero HIR root/fallback
dispatch. Forged-image tests independently reject a foreign suspension
owner, invalid force operand, and inconsistent result payload. The
reference fixtures with console output and general injected file reads
remain useful for qualifying later host/cursor work; their success is not
a VM ownership claim. Eager startup, arbitrary host leaves and contextual
action plans are outside this cohort. HIR remains the default.

    cargo test --locked --features backend-audit --lib actio
    cargo test --locked --features backend-audit --test data actio_ii
    python3 -B tools/transitus_census.py
