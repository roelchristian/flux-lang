# Actio II (0.99.07): general suspension and ordinary force

This checkpoint supplies a design and reference fixtures, not executable
action lowering or a release gate. The source baseline is Reditus
54ba95d6969b355624a81d5df6943492538f6db2. Use its existing verified
return-site conventions. T.03 supplies block steps and typed local values,
T.04 supplies callable/capture/evidence ownership, and T.06 supplies checked
lexical-control exits. Integrate only after those interfaces are stable.

## Distinguish construction, forcing and returning an action

Flux's ordinary callable body is pure even when it returns an action.
The parser starts a callable body with effect = false in declarations.rs
and does the same for lambda bodies in expressions.rs. It rejects direct
force in an ordinary callable and disallows &!. An active effect count is
an additional runtime invariant, not a reason to admit either rejected form.

A valid crossing is ordinary construction and return of a captured plan,
explicit force in an admitted action body, and ordinary calls from the
forced body before that action returns. A second action can be captured,
returned as the payload of the first, or explicitly forced from inside it.
Constructing or returning either action never executes it. The mixed.flx
and nested-payload.flx fixtures distinguish these cases. A native cursor
requesting a force during an ordinary call requires its own verified
native continuation; do not simulate it with new grammar or reified Execute.

## Executable boundaries

1. **Verified suspension site.** Admit a plain suspended block from
   independently admitted HIR. Bind its exact source ExprId to an
   executable owner, verified block layout, captures, evidence and result
   type. Check initializer/step order and symbol ownership using T.03.
   Construction retains the authored block and its capture environment
   without entering it, checking host authority or caching an evaluation.
   Prefer the existing Action::Block carrier and a lookup through the
   active admitted image; do not put a bare executable PC in an escaping
   action.
2. **Verified force site.** Pin the expression origin, lexical effect
   scope, operand type, destination type/register and post-force resume
   PC. The operand must already have completed. Resolve the suspended
   owner against the admitted result and capture layout. Dynamic action
   values may legitimately name different admitted blocks: it is the
   pairing of a value's exact authored origin with its verified executable
   owner that must not be substitutable. A rejected site must not start
   the force or repeat operand evaluation.
3. **Extend Reditus' LIFO contract.** Reditus pins an ordinary call's
   post-Finish PC and a force's still-live Finish PC. Neither can
   impersonate the other. Extend its one logical stack to allow multiple
   force frames. A general force frame owns the caller activation and
   live-scope floor, verified action owner, destination, authored force
   span, retained action and block/effect lease. Use tracked storage for
   the general cohort; the original bounded cohort can keep its inline
   slot. Do not add a second priority-ordered stack. Tail transfers can
   replace a verified ordinary leaf, never skip a live action return or
   initializer publication boundary. Future callback yields and shape
   checks attach obligations to these ordered returns.
4. **Preserve native force order.** Keep the checked Execute charge,
   active-effect check, before_force cancellation/native-bridge check,
   plain-block action depth check and frame layout check at their
   existing provenance. Enter the fresh block once. On success, settle
   its owned block and effect leases, perform the post-force checkpoint
   and publish to the still-live caller expression. A fatal fault,
   cancellation, grant denial or resource refusal must not resume the
   caller, replay the leaf or run its later effects. Handle ordinary
   typed failure/absence through its admitted policy, not as a fatal
   control transfer. Reclaim frame state only when the actual result is
   frame-free or its necessary captures have been independently retained;
   a returned action can own a capture from the forced frame.
5. **Keep reference boundaries explicit.** Before claiming a route,
   admit the action cases it requires or declare an explicit measured
   boundary for its already-evaluated operands. T.07 owns plain
   suspension and ordinary forcing. Broad contextual cursor scheduling,
   recovery/finalization and new host-leaf coverage belong to T.09.
   Unsupported producers must not trigger hidden recursive execution
   after a VM force commits. Retain HIR by default. Compare logical
   work/depth/cancellation/provenance separately from physical memory.
   Use grants of the actual invocation, never a cached authority decision
   obtained during construction or image admission.

## Independent gate for the implementation

Retain independent typed-HIR admission. Derive each suspend/force owner,
capture/evidence layout, result type and exact resume sequence from that
HIR rather than trusting emitter metadata. Reject these cases before
instructions or effects:

| Corruption | Required rejection |
| --- | --- |
| Emitter substitutes a same-result sibling block for an authored owner, or a block ID comes from a different image | Wrong lexical owner even if signature and in-range ID match |
| Ordinary call or native cursor result used as a force-body return | Wrong lease kind; older action lease remains untouched |
| Same-type destination swapped, force resume skipping Finish, ordinary resume re-entering Finish | Wrong result slot or checked expression lifetime |
| Capture layout/evidence index from a sibling; forged payload type | Wrong static owner or type, not a sampled runtime value-tag check |
| Execute admitted in an ordinary body or with an unsupported composed/contextual operand | Invalid effect boundary or explicit scoped decline |
| Wrong tail/branch target, selected failure scope or shape obligation | Reject a malformed resume without consuming an older lease |

Add an independent refusing evaluator boundary for the enrolled cohort.
Require positive construction, force-entry, return and ordinary-call
witnesses with zero reference expression dispatch, root force and silent
fallback. Test both successful and aborted nested forces. Existing
Registrum parity is a baseline, not that ownership proof.

## Reference fixtures

| Fixture | Independent expected observation |
| --- | --- |
| inert.flx | With no grants, exit 0 and no output; a prepared faulting block is inert. |
| replay.flx | Exit 0; print 20, 40, 20 using two distinct captures and one replay. |
| mixed.flx | Exit 17; two nested explicit forces, and an ordinary twice call returns to the inner body. |
| nested-payload.flx | Exit 21; outer, between, inner. First force doesn't force the returned action. |
| live-grants.flx | Injected input; same prepared program: denied, granted, read-only, denied. |
| depth-work.flx | Exit 7 with adequate resources; exact reference failed spans for insufficient depth/work. |
| fatal-use.flx | One entered line; the fault blames the ordinary callee and nothing resumes. |
| outside-effect.flx | Direct force in an ordinary callable is rejected during parsing. |

The Rust test also injects cancellation through the first output callback
and verifies that independent raw HIR admission rejects a cross-scope
captured load. On this baseline the raw HIR validator is explicitly
structural: a probe changing an authored body's declared action payload
from natural to integer without changing its natural tail was admitted.
This is a required negative for T.07's new executable verifier, not evidence
that the current raw validator rechecks this relation. Grow the reference
tests with a forged executable-image suite and strict actual ownership
during T.07 itself.

    cargo test --locked --test data actio_ii
    cargo fmt --all -- --check
