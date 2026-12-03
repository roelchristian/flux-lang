# Nucleus II: callback-free packed occurrence metadata

This increment prepares a read-only candidate on the verified .08 tree
(`1cb3debadbda27513ab61d8d947be7b0fd63c4fd`). It does not add an executable
opcode, enable a backend, change the current numerical executor or retire
a reference path.

`flux plan` records the bounded tape as `verified pure occurrence tape`
for the eligible callback-free part of a packed numerical candidate. It
shows the number of distinct authored occurrences and ordered operand
links, never an execution witness. Both the tape and the existing ready
planner use the actual checked-kernel classifier. The tape's literal
classifier records a source occurrence and its checked domain without
decoding its numeric atom. Leaf loads retain authored symbol and source
identity but are not read. User callbacks and opaque subexpressions
decline this tape without affecting the current runtime's distinct
checked callback or staged schedules.

The independent verifier walks source children rather than candidate
links. It recomputes each operand window and validates its exact
left-to-right links, whole/scalar domain, lift, operation, source origin,
and completeness. It does not accept predecoded values, arbitrary
register names, shared common-subexpression slots, or windows that point
to another occurrence. A malformed inventory can never stand in for an
admitted numerical schedule.

## What is not verified here

| Obligation | Where it must be established before activation |
| --- | --- |
| An evaluated value for each syntactic input | A verified executable owner with in-scope lexical slots, or a declared staged-input continuation; the tape's indices are **not** VM register slots. Missing or uninitialized values must preserve original source lookup precedence and diagnostics. |
| Actual VM call/register window | The executable image verifier must bind ordered source occurrences to available result and operand registers at a named owner and exact resume position. Match type, evidence and liveness; do not infer a register mapping from this tape's child-link offsets. |
| There are no effects or opaque callbacks to replay | Ready speculation may only inspect already available values. T.07–T.10 supply the common continuation boundary for a committed source input; an action or opaque callback never executes to create a speculative ready value. |
| Physical shape, broadcasting, packed layout, budget and guards | Check actual extents/strides, compatible packed representation, entry depth, cancellation, exact guards, work and memory at the appropriate scheduled boundary. The tape is source admission only and has no live shape or budget. |
| Ordered fallback after a tentative fault | Initial ready-candidate probe does not commit language work; on speculative fault resume checked source-order instructions. A staged computation that has already evaluated its input must instead consume that value once and run the remaining verified stages. Do not conflate the two. |

Keep the existing ready and staged HIR routes active until the chosen VM
candidate owns their input scheduling and passes the positive route gate.
Emit separate actual execution witnesses for ready VM packed commit,
source-order VM replay, staged input return and staged packed versus
generic completion. A plan report or a packed kernel's successful result
alone does not prove their ownership. For final qualification, test
ordinary CLI, its checked alias, REPL and embedding without reference
re-entry, and repeat paired uninstrumented performance measurements on
the integrated image.

Tests pin the 32-occurrence admission bound, reject forged source/domain,
operator, lift and operand window/link changes, and check that repeated
loads retain separate authored occurrences. They compare application
failures across both optimizer policies, including fuel exhaustion and
earlier authored overflow versus a later division by zero.

## The initial owned ready-body route

The opt-in machine can now execute a narrow named, unshaped body whose
outer dyadic real-array fork has one checked native stage on either
input. Every leaf must be a real-array formal already installed by normal
checked application. The two or three arithmetic/comparison instructions
are ordinary verified VM calls with exact register windows. The compiler
declines deeper trees, nonformal leaves, computed operands, static shape
contracts and arbitrary callbacks for this route.

Only after the machine admits and charges the root expression does it try
the existing callback-free ready proof. A dynamic miss leaves ordinary
instructions selected. A tentative fault leaves an actual VM source-order
replay; it never returns to recursive HIR or reruns an authored effect.
A successful result goes to the register of that same verified call, then
to its exact `Finish`, preserving publication and return guards. The
machine does not copy tape-link indices into register indices. Its
executable verifier independently reconstructs each authored child slot,
and the ready boundary reuses the immutable root call, destination,
`Finish`, and return.

The developer phase counters `vm_ready_packed_commits` and
`vm_ready_packed_replays` identify this actual VM route. They add no
permission, resource admission, CLI selector, or audit schema change.
Rust tests include the reference evaluator tripwire around the owned
body, limits and first-fault checks, and rejected forged operand windows
and finish registers. The reference scheduler still owns cases outside
this cohort. This is not general packed-region support; and in
particular, no committed or staged input can enter this initial route.

## T.10 integration and staged input boundary

The ready route can run inside an admitted T.10 query callback without
creating a separate machine. A joint fixture in
`nucleus_ii/ready-in-query.flx` enters one query callback, drains a bounded
stream, publishes an ordered seeded fold, and then runs a ready packed body
on a transposed section. The unoptimized VM runs the exact native replay
calls instead. Both policies compare ordered output and work with HIR.

A genuinely staged region, whose leaf is a computation rather than a
ready formal, is not admitted by this increment. The reference-staged
driver charges stage entries and then evaluates the input itself.
Calling it after VM publication would evaluate the input again or charge
stages twice. Alternatively jumping straight to the existing packed emitter
would not run the inner call's shape/volume and work checks or its
`Finish`, which guards the result and releases its original frame scope
before the next stage. This is not justified merely by the totality of
cellwise real negation.

Leave the reference route selected before claim until a verified
post-input site can reuse the original inner finish and frame mark, or
prove an equivalent settlement at the same guard boundary. The site
must bind the original destination, input register, and next PC without
moving a host call across the input publication or losing the exact
ordinary suffix on a dynamic decline. The staged canary pins an
effectful, strided leaf executed once, including signed zero, and asserts
that ready counters remain zero under both optimizer policies.
