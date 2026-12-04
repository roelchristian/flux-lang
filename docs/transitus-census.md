# 0.98.01 Census: who executes an admitted Flux program?

Consummatio updates are recorded in the live
[`transitus-census.tsv`](transitus-census.tsv) domains and
[execution remediation record](consummatio-remediation.md). The programme
adds complete-callable startup, generic invocation, contextual Map,
sequence Bind, stable Sort, equijoin and linear/query continuations. The
historical cohort examples below explain earlier boundaries; they are not
a claim that current startup is scalar-only or host forcing is one leaf.
Remaining unsupported language/data/method/native protocols still block
cutover regardless of passing workload counts.

**The checked HIR evaluator remains the default.** Shared startup installs
global bindings and orders their initializers. `--backend vm` requires
verified startup and root ownership, and refuses reference execution.
`FLUX_REGISTRUM=1` still allows mixed Preview when no explicit policy is
specified: a verified closed root can run through the register route,
while other roots retain the HIR driver. A VM instruction in a profile, or
a native kernel reached from it, does not establish that the VM ran the
enclosing program. Radix enumerates absent entry, verified action, verified
scalar non-action diagnostic, and reference. A guarded root need not contain
a contextual combinator, but its host-force producers still need exact
admission.

From the repository root (Python standard library only):

    python3 -B tools/transitus_census.py
    python3 -B tools/transitus_census.py --json > census.json
    python3 -B -m unittest discover -s tools -p test_transitus_census.py

The JSON enumerates each reviewed name, its owner, the **scope of that
claim** and an evidence pointer. The command fails rather than publishing an
apparently complete report if a tracked identity changes without review.
The existing Linux job runs both checks; no extra runner or backend switch
is needed.

## Read the categories at the stated boundary

| Owner | What the row establishes |
|---|---|
| VM-owned | Only the named instruction/activation/return transition in an independently admitted and selected register image. |
| Native-owned | Rust owns the listed calculation, plan or continuation. This does **not** make callbacks, host entry or the entire operation graph VM-owned. |
| Mixed | Different parts or admitted domains have different owners. The domain field names the split. |
| Unsupported | No independent VM owner is established for the entire stated construct. Existing Flux execution is not thereby rejected. Non-executing APIs have their own `noexec` policy rather than counting as cutover blockers. |

Examples in the tracked implementation:

* Cases within admitted bodies can branch in the register loop. Exceptio II
  also schedules ordered match and Result recovery arms and same-activation
  lexical failure transfers in admitted first-order function islands.
  Native pattern and lexical frame primitives are shared; the reference
  still handles unadmitted operands, control shapes and effects, and can
  enter standalone selected-arm images. Closed roots separately admit local binds, pure
  reusable suspension and bounded wildcard scalar-result recovery. Reditus lets an admitted closed root or its forced plain block call
  scalar functions without leaving the machine or prematurely resuming the
  action's caller. Closed tuple construction and projection are limited structural cohorts.
  Constructio II moves ordinary block scheduling and admitted first-order
  record, sequence, dictionary and nominal construction into VM islands.
  Shared native builders preserve preflight, key/value interleaving and
  resource accounting; general suspended blocks remain separate.
  Captura II schedules checked callable construction and reification,
  retains escaping frames according to the shared policy, and follows
  admitted lexical partial/call ownership. Callback-free contextual
  injection requires a recognized lexical constructor at ingress; opaque
  native callback paths and general dynamic call targets are not claimed.
  Actio II admits a complete plain-action image for a checked lexical cohort.
  Captured action values, repeated forces, and ordinary calls can retain several
  ordered return owners without recursive HIR re-entry.
  The one `sys.pid` leaf uses the shared host adapter and current grant.
  Mensura V adds a limited direct named shape-call descriptor. Its verified
  continuations own nested return checks within eligible islands, not outer
  HIR preparation, indirect shaped applications, or general shape execution.
  These are not claims of general actions, patterns or host effects.
* The scalar Add payload remains native: Callee::Scalar calls eval.core.
  The bounded native site admits sixteen additional operation identities
  across dense, query, stream and closed Optional families, subject to
  signature and register constraints. Constructio adds dense permutation
  and logical-order materialisation. The T.11 dense-view cohort also admits
  axis reversal and sections when the source and result have the same
  primitive element type. The shared kernel retains rank, bounds, offsets
  and strides. List transpose and nominal element types still take HIR.
  Testimonium admits only scalar Optional
  injection, presence and unwrap; it does not enroll actions or callbacks.
  Other signatures remain on their original path. Fold only qualifies for
  the callback/return protocol at an admitted strict-sequence
  site with an eligible user reducer. Continuatio II additionally admits
  strict sequence fold and scan sites whose operands and both callable stages
  can be verified inside one machine. In explicit VM mode, Traversatio VI
  also admits a whole-action image (without startup imports) whose strict
  scalar fold or scan selects between two independently verified reducer
  producers. Each producer carries its own ordered prefix and residual body;
  a matching signature or a sibling residual does not convey ownership.
  See [the dynamic seeded witness](../benchmarks/traversatio_vi/README.md).
  Other shapes, open evidence, unproven callbacks and seeded owners reaching
  deferred demand keep their old paths.
  Whole-action images containing a seeded or contextual site decline when
  unproven deferred demand is present. Ordinary, seeded, contextual and
  forced owners share LIFO order; shape guards key on combined logical depth.
  Actio III adds owned contextual pure/map/bind plans and exact typed
  Optional/Result map/bind for closed unary Flux callbacks. Checked source
  producers and bind-returned actions are verified before entry. The cursor
  yields owned blocks and callbacks back to the machine; exact guarded
  file-read and console leaves go through the original force-time adapters,
  once. The reference driver still executes unowned plans, including opaque
  action carriers, arbitrary native operations and generic finalization.
  Traversatio V owns verified inline linear stream plans, whole-table
  query reshapes, and strict Optional/Result traversal over admitted
  primitive sequences. The same ordered return stack consumes one native
  demand token at a time; opaque, abstract, and action traversals are not
  included. Closed scalar Optional absence now fits ordinary VM islands.
  See [Traversatio V](../benchmarks/TRAVERSATIO-V.md), [Nucleus](../benchmarks/NUCLEUS.md) and the
  [audited route regressions](../tests/tooling/backend_audit.rs).
* Initium can claim the entire startup schedule for an opt-in full scalar
  image with at least one initializer and only scalar initializer returns.
  The machine owns initializer entry and return; the verified schedule owns
  publication to root lexical slots. Callable shells still use shared native
  frame installation. A reference-evaluation attempt during claimed startup
  fails immediately. This does not claim the final program entry or broader
  startup (see [Initium](../benchmarks/initium/README.md)).
* Program preparation is not execution. Running a file, running an admitted
  HIR program, viewing a REPL value and profiling a prepared program all pass
  through existing host orchestration; the census does not label them as
  VM-owned. Plain file execution and `run-hir` share the `cli` witness
  and opt-in switch; invocation-level tests distinguish those commands.
  The JSON distinguishes REPL inspection from evaluation.
* No new backend or timing metrics are introduced here. Reuse [Machina VII
  execution measurements](../benchmarks/MACHINA_VII.md), native-call
  counters and independent differential workloads. A sampled counter only
  witnesses the measured path. Rerun workload and cutover gates on the
  integrated F.01–F.05 tree; this PR is neither that run nor a production
  cutover receipt.

## Scope and maintenance

The [reviewed catalogue](transitus-census.tsv) pins **names**, not enum
ordinals or source line numbers. It covers admitted HIR expressions, call
targets, local steps, both pattern families, literal representations, each
canonical CoreOp, checked operation evidence, runtime values, function
and action variants, effect/stream/query continuation families, machine
instructions and source origins, and core public execution interfaces.
Ingress covers the file/REPL and enumerated CLI modes, source/path, prepared
and admitted HIR APIs and the force/initialization boundaries. Aliases in
the language registry are not additional operations.

To add a construct in one of those domains, explicitly assign it to an
ownership policy in the TSV. For a new, genuinely different route, add a
policy with its admissible domain and an implementation anchor; add an
independent test or differential witness before claiming more ownership.
Moving or retiring source requires updating the matching declaration.
Where a *new* representation introduces a new source type or external
entry module, add that source to the checker as part of the same review.
The bounded Rust item reader deliberately rejects unfamiliar syntax in
tracked enum declarations instead of guessing.

This is a **source coverage inventory**, not coverage of every possible
program, every host capability or every internal Rust function. The
eligibility identity checks verify the scalar and native allowlists and the
native decline arm. A separate check pins disabled-by-default admission and the
CLI opt-in selector. These checks do not prove arbitrary changes to guards, semantic
parity, performance or reachability. The category totals count heterogeneous
source constructs, not workloads or percent complete.
