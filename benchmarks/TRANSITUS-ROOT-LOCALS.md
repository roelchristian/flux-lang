# Straight scalar root locals

This opt-in Transitus checkpoint extends root suspensions in programs without top-level
declarations to at most sixteen straight scalar value bindings and a natural/unit
tail. It does not admit local functions, general evaluation steps,
captures, opaque actions, or conditional bodies in this binding cohort.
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
