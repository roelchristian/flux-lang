# Straight scalar root locals

This opt-in Transitus checkpoint extends root suspensions in programs without top-level
declarations to at most sixteen straight scalar value bindings and a natural/unit
tail. The tail can contain one top-level scalar conditional with one
Boolean predicate and two arms. Conditional initializers, nested or
multi-predicate control, local functions, captures, opaque actions,
and general evaluation steps remain outside this binding cohort.
Unsupported entry plans decline before execution.

Each verified declaration prepares its lexical slot at the original
binding span, executes the ordinary verified scalar initializer, and
stores only on successful completion. Only a previously stored slot may
be read by the next initializer or tail. The independent verifier checks
the checked HIR order, typed registers and exact site/slot ownership.
Neither physical slot reservation nor writing adds logical work.

The independently verified root-local image is limited to 64 temporary
registers and 16 expression scopes. Its dedicated runner uses bounded
inline scratch only for reached destinations, with no tracked
allocation before either an initializer or its guards. No other
machine uses those carriers. The lexical arena and tracked slot
backing remain those of the existing checked frame; physical scratch
representation remains distinct from logical work accounting.

Use `benchmarks/transitus/root-locals.flx` for an ordinary status-42
script. Its opt-in audit must show two real local stores, a constructed
and forced root, and zero HIR, fallback or legacy-root entries. Default
execution is unchanged and the full Transitus gate is not weakened.

For a root with local stores, only the authored tail can use the
existing scalar conditional instructions. The verifier independently
checks the predicate, the exact forward false and join edges, each
arm's source and result type, and both writes to the same result
register. It sees both arms, but the runtime leaves the conditional
expression scope before entering only the selected arm. The unchosen
arm cannot charge logical work, poll, read a slot, materialize a
numeric literal, or produce a diagnostic. Skipped register positions
are empty cells in the same bounded inline scratch, not a new lease.
Both arms and every initializer must fit the existing 64-register
and 16-scope proof, even if one arm never runs on a particular input.

`benchmarks/transitus/root-branch.flx` exits 42 despite a fatal
division in its unselected arm. Its ordinary and checked opt-in CLI
runs each observed 23 executed instructions, one real local store,
one root construction and force, and no HIR or fallback. Reversing
the condition and branch order exercised the false edge with 22
instructions. Independently selected division and exact numeric
faults retained their authored spans. These are bounded debug
observations; the default and full cutover gate remain unchanged.

The inline bound is a limit on the admitted image, not a replacement
for the caller's depth, frame, exact-number or work policy. A root outside
the bound declines before execution. The inline root retains budgeted
lexical-frame and scalar payload allocations; it does not borrow space
from future declarations. Ordinary HIR and general VM machines do not
reserve these arrays.

In the tiny-cap regression, two programs have the same local layout and
the same failing first initializer; only an unreachable later initializer
is enlarged. The opt-in run matched the default's exact diagnostic under
both optimizer policies at the tested caps. A separate 72-case sweep
against the pinned debug reference covered 1 to 8,192 bytes (12 matching
memory faults and 60 matching division faults). This is not a claim about
all physical limits or a full VM release gate.

Independent validation also found no mismatches in 192 CLI, 1,232
logical/depth/frame/exact, 38 live-route profile, 510 active-memory,
696 same-layout suffix and 248 legacy/native stack comparisons. The
measured legacy action recursion boundary stayed unchanged in debug
across both execution and optimization modes.

## Reusable ordinary suspensions

The same opt-in root now admits one stored, plain, step-free
suspension whose scalar body is independent of its creator's activation.
The action value keeps the original authored block and lexical owner;
constructing it creates no child frame and does not run its body.
The separately verified descriptor identifies the block body once.
Only explicit checked force of a ready action slot can enter that
body. Repeated force creates a fresh block scope rather than memoizing
a result.

The ordinary root and explicit nested force use the same block-frame
admission, ownership and force polls. Explicit force preserves its
caller's live expression scope, charges the force after its operand,
and resumes the caller only after the child result, scope cleanup
and post-force poll. The two live blocks fit the existing inline
scratch: at most 64 registers in total and eight nested expression
scopes per block. This admission bound does not replace the caller's
work, exact-number, depth, frame or memory limits. Capturing blocks,
typed scopes and context actions, multiple nested declarations,
and native host effects still decline before execution.

The ordinary and checked CLI runs of `benchmarks/transitus/ordinary-suspension.flx`
exit 42 with one constructed action and two actual body entries and
returns. The audit must show no HIR dispatch or fallback. The retained
frame limit of three suffices for sequential re-forcing; a smaller
limit identifies the authored nested block before running its body.
A separate unforced division-by-zero body stays inert and reports one
construction and no body entry. These are debug parity observations,
not release performance or a cutover receipt.

## Closed scalar Result recovery

A local with checked primitive success and error types may be initialized
by an explicit pure `^0` or `^1`; the VM still invokes the existing
Result constructor kernel after executing its authored operand. The ordinary
root's scalar tail may recover this ready local with one wildcard arm.
On success it returns the payload without entering or allocating the arm.
On typed failure it allocates the same lexical frame at the authored
recovery site and enters the arm as a tail, inheriting the previous cleanup
mark. Fatal operand errors and cancellation are not recoverable values and
never reach this selector.

The verifier reconstructs both result types, local readiness, the exact
source and destination registers, the selected arm owner, and the forward
success edge from the checked source. A full opt-in audit of
`benchmarks/transitus/root-recovery.flx` must exit 42 with one observed
handler body and zero HIR or fallback dispatches. A success with an
unreachable dividing handler and fatal argument evaluation are complementary
controls. This does not compile general recovery patterns, lexical
`^ =>` raising or propagation, typed-action force, or host cleanup; those
continue through their existing routes. The default backend is unchanged.
