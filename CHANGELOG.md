# Flux changelog

See the [language reference](docs/specification.md) for current rules, the
[pinned archive](https://github.com/roelchristian/flux-lang/blob/7562ea9f8b3048f92ce858d7646409f69f977d50/docs/archive/README.md)
for early plans and measurements, and the [reference history](https://github.com/roelchristian/flux-lang/commits/main/docs/specification.md)
for later snapshots.

| Drafts | Changes |
| --- | --- |
| [0.89](#draft-089-economia-ii) | Structural, relational, and contextual composition |
| [0.88](#draft-088-applicatio) | Counted, aligned, ranked, and derived application |
| [0.87](#draft-087-concordia-iv) | Checked sorting and uniform attached operators |
| [0.86](#draft-086-canonica) | Canonical-only execution and explicit source migration |
| [0.85–0.78](#draft-085-oeconomia) | Symbolic derivation, contraction, structures, and syntax measurements |
| [0.77–0.72](#draft-077-potestas-ii) | Effects, shapes, comprehensions, traversal, and Brevitas |
| [0.71–0.64](#draft-071-probatio-ii) | Nominal instances, evidence, and canonical defaults |
| [After 0.63–0.56](#after-draft-063) | Algebraic witnesses, effects, and constructor polymorphism |
| [0.53–0.40](#draft-053-monas-ii) | Contextual operators, text, neighborhoods, and syntax migration |
| [0.39 and earlier](#draft-039) | Runtime, arrays, streams, and foundational drafts |

## Unreleased

- **Transitus B (0.101.06 Compositio):** Let a verified action root use
  already-published startup values without entering HIR. Compose the
  query, stream, fold and packed witnesses with a checked table-to-rows
  projection. Opaque demand and the production default are unchanged.

- **Transitus B (0.101.05 Radix):** Verify ordinary guarded action roots
  without relying on an unrelated contextual operation. Root construction,
  forcing, fallible scopes and ordered traversal can stay on one VM.
  Inspection still returns suspended values without forcing them a second
  time. HIR remains the default.

**0.101.04 Initium II** — Admit complete closed aggregate startup schedules,
including exact dense and column-table constructors and inert captured values,
under the existing independently verified lexical layout. No backend default
or root/effect force ownership change.

- **Transitus (0.101.03 Unitas):** Verify one program-level map of startup,
  entry, callable and native continuation ownership across existing images.
  Keep legacy bridges explicit, without changing lowering coverage or the
  production backend.

- **Transitus B (0.101.02 Electio):** Select reference HIR or verified VM
  execution consistently through the CLI, REPL, and scoped Rust embedding.
  VM selection refuses incomplete ownership without running or restarting on
  HIR. The production default remains HIR; the mixed Registrum preview is
  still available as a separate developer mode.

- **Transitus (0.101.01 Probatio V):** Optionally attribute bounded reference
  evaluator entries to startup, roots, callbacks and actual VM transfers.
  Preserve schema-2 receipt compatibility and the HIR default.

- **Transitus B (0.101.19 Concordia V, infrastructure):** Add manual
  Linux, Windows and Apple Silicon candidate-evidence collection, with
  exact runtime identity and unresolved performance gates kept explicit.
  This does not qualify the VM or switch the default.

- **Spectrum:** Add full and index-selected symmetric real eigensolvers in
  `lin`, and `lin.eigsh_apply` for budgeted matrix-free approximations
  with measured residuals, not certified eigenvalue indices. Cover the new
  `lin.nonsymmetric` and `lin.badrange` alternatives in exhaustive
  `linerr` patterns. No syntax or default execution backend changes.
- **Mathematica II (0.100.01 Concordia Mathematicorum):** Add a registry-driven
  [mathematical API census](docs/mathematica.md), a checked Flux composition
  example, and a policy for comparing semantics, authored density and runtime
  cost before moving mathematical code. No native behavior or syntax changes.
- **Mathematica II (0.100.03 Diagonalis):** Share diagonal geometry across
  array extraction, linear diagonal construction, identity and trace.
  Construct eligible packed diagonal matrices directly, retaining typed
  shape errors, exact/decimal fallbacks and scalar trace order.
- **Mathematica II (0.100.07 Mathesis II):** Fuse verified ready real
  transcendental arrays without materializing intermediate stages. Keep
  reference diagnostic order on speculative failure, signed-zero behavior
  and exact-wide rounding. See the [Gaussian gate](https://github.com/roelchristian/flux-lang/blob/b174e44e76b60b4f2216bdaf46ddd76be99978f7/benchmarks/mathesis_ii/).
- **Mathematica II (0.100.08 Polynomium II):** Evaluate scalar, sequence,
  or dense point batches by ordered Horner and preserve their shape.
  Use rank-one dense coefficients with the existing polynomial operations;
  multiplication remains full Cauchy convolution, not valid-window convolution.
- **Mathematica II (0.100.09 Factorisatio):** Prepare tracked, reusable real
  LU, QR and Cholesky solvers once; apply them to vector or columnwise matrix
  right-hand sides. Existing one-shot operations remain available.
- **Mathematica II (0.100.10 Complexa II):** Add checked complex inner
  products, matrix composition and adjoints. Eligible dense backings
  preserve the two binary64 components directly without changing
  scalar arithmetic, branch cuts, ordering rules or host limits.
- **Mathematica II (0.100.11 Probabilitas II):** Evaluate checked distributions
  over strict real sequences and dense grids. Produce packed `rng.samples`
  with the same explicit successor as repeated version-1 draws.
- **Mathematica II (0.100.12 Brevitas Mathematica):** Use direct matrix-vector
  contraction and strided transposes in the examples. Preserve ordered
  semiring callbacks and typed validation, and add checked Bratu, weighted
  regression, seeded Monte Carlo and compact Hamiltonian examples.

- **Transitus (0.99.08 Continuatio II):** Schedule admitted strict sequence
  fold and scan operands and both curried callback stages on one opt-in VM.
  Settle shaped returns before accepting elements; retain HIR by default.

- **Transitus (0.99.07 Actio II):** Run independently verified plain-action
  suspension, captured action results and nested ordinary forces in one
  opt-in machine. Keep current host grants, exact force/return order and
  the HIR default. Context plans and unadmitted startup remain on their
  earlier routes; this is not a production cutover.

- **Transitus (0.99.06 Exceptio II):** Schedule checked match and Result
  recovery arms, fallible scopes and typed transfers inside eligible
  first-order VM islands. Preserve reference guards, exact failure spans
  and cancellation; leave general action execution and the default unchanged.

- **Transitus (0.99.04 Captura II):** Verify opt-in closure construction and
  reification, lexical partial and indirect transfer, and callback-free
  contextual injection under an admitted witness. Preserve escaping
  environments, and keep the reference evaluator as the default.

- **Transitus (0.99.03 Constructio II):** Schedule checked ordinary block
  bindings and first-order structural construction in opt-in VM islands.
  Preserve lexical and allocation behavior in the reference route and retain
  HIR as the default.

- **Transitus (0.99.01, Initium):** Execute the independently checked startup
  schedule with the opt-in VM for full scalar initializer cohorts. Preserve
  callable installation, logical work, cancellation, failure and slot order;
  unsupported programs keep reference startup and HIR remains the default.

- **Machina VII (0.91.07):** Dispatch selected dense, deferred-query and stream
  operations from verified VM islands over checked whole-value registers.
  Share native invocation and preserve the pre-operand numerical and
  relational optimisation schedules. See the [Nucleus gate](https://github.com/roelchristian/flux-lang/blob/b174e44e76b60b4f2216bdaf46ddd76be99978f7/benchmarks/NUCLEUS.md).

- **Machina VII (0.91.06):** Resume the checked strict sequence fold from
  scalar VM callback returns and dispatch verified scalar bodies of selected
  pattern and typed recovery arms. Selection, suspended action forcing
  and host authority retain their checked reference contracts.

- **Machina VII (0.91.05):** Execute verified scalar bodies of escaping
  closures and local recursive callable groups; reuse owned capture slots
  and compact primitive evidence, keeping unsupported instances in HIR.

- **Machina VII (0.91.04):** Verify contiguous application windows, closed
  first-order indirect calls and partial application in the experimental VM.
  Saturated wide scalar calls transfer register values without an argument
  vector. Shape-bearing calls keep the reference admission and return checks.

- **Machina VII (0.91.03):** Execute the verified closed scalar register image
  with iterative continuations behind the developer-only Registrum switch.

- **0.90.01:** Lift direct complex and named scalar calls over
  sequences or dense arrays, preserving strict alignment and broadcasting.
- **0.90.02:** Add explicit `:cx` conversion for numeric scalars,
  sequences, and dense arrays, without implicit complex promotion.

- **Memoria II (0.92.06):** Use admitted, immutable local captures for
  eligible escaping closures and suspended blocks instead of retaining
  their defining frames.
- **Memoria II (0.92.05):** Use admitted lexical slots for local and
  root reads, with bounded slot-buffer reuse on same-layout scalar tails.
- **Memoria II (0.92.03):** Skip closed callable instance fitting and encode
  primitive and simple contextual witnesses in activation-local evidence IDs.
- **Machina VII (0.91.01):** Add opt-in HIR execution counters and a verified
  [baseline suite](https://github.com/roelchristian/flux-lang/blob/b174e44e76b60b4f2216bdaf46ddd76be99978f7/benchmarks/MACHINA_VII.md) without changing the backend.
- **Expurgatio:** Remove the obsolete canonical-mode flag, Rust syntax
  selectors and no-op preparation policy. Successful preparation exposes
  checked HIR directly.
- Ordinary parsing and module loading no longer carry historical profiles
  or rewrite state. Historical and intermediate conversion use the
  [pinned converter](docs/migration.md#frozen-converter-handoff).
- Retire the old `table` native namespace in favor of `df`. Do not
  substitute the numerically distinct `stats.sd` with `stat.sd`.
- Share callable elaboration, contextual kernels, structural access and
  ordered traversal. Reuse checked contraction geometry, key lookup and
  table views while retaining resource-sensitive fallbacks.
- Consolidate loaded-graph preparation across embedding, CLI and REPL.
  Ordinary inference, independent HIR admission, and runtime fixtures now
  use canonical source. Older private syntax comparisons remain test-only.
- **Machina VII (0.91.02):** Derive and verify a private executable
  register image for closed scalar HIR. Developer inspection can report
  admission; ordinary execution still uses the reference evaluator.

## Draft 0.89 Economia II

- Share compound/qualifier metadata in the lexer, parser, formatter and help.
- Add irrefutable bindings and generators, shared-root projections, mixed
  immutable edits and disjoint structural record expansion.
- Add checked join projections, semi/anti joins, and flat grouped summaries
  without removing eager join or ordered grouping barriers.
- Add seeded reduction derivatives, paired contraction vectors, ordered
  multi-axis sums, counted sequence products and eager dictionary generators.
- Add compact pipelines, static shape and proved-access qualifiers,
  explicit Optional paths, and combined force and propagation in action scopes.
- Make structural materialization explicit, and admit module-local transparent
  type aliases without new nominal identities.
- Check the composite reconciliation against an independent oracle and
  preserve validated 0.88 migrations through a separate reader.


## Draft 0.88 Applicatio

- Use the same lexical callee convention in `@`, `@@`, and `@@N`.
  Group computed callees; the checked 0.87 migration inserts required grouping.
- Separate aligned mapping (`@:N`), applicative lifting (`@::N`), and dense
  Cartesian mapping (`@*:N`). Counted combinators, rank qualifiers,
  argument permutations, and attached derivatives extend the same family.
- Compare aligned application with explicit tuple pairing in the
  [Oeconomia control](https://github.com/roelchristian/flux-lang/blob/b174e44e76b60b4f2216bdaf46ddd76be99978f7/benchmarks/oeconomia/applicatio/README.md).
## Draft 0.87 Concordia IV

- Bundle terminal syntax highlighting and startup guidance in the installed
  interpreter; `flux repl` explicitly opens the same stateful prompt as `flux`.
  Piped sessions remain plain; `NO_COLOR` and `TERM=dumb` disable syntax colours.
- Add `arr.get` for scalar access at statically proved dense coordinates.
  Preserve dynamic optional lookup and runtime guards on shaped wrappers;
  exercise the access in the Mensura fixed-grid calibration workload.
- Add source-level [composable acquisitions](examples/modules/effects/acquisition.md)
  with suspended dependent bind, reverse release order, and complete typed
  cleanup outcomes. Use existing iterative action plans and flat release
  lists without changing native stack guards or bracket helper contracts.
- Add nestable `{- ... -}` block comments across source files, interpolation
  fields, and the REPL. Preserve block comment text when formatting and keep
  embedded triple-hyphen lines out of source documentation.
- Ordinatio II: share a checked, stable ordering permutation across
  sequence and table sorts, deferred queries, and grading. Track scratch,
  poll cancellation, and preserve input order on ties in either direction.
- Morphologia: share recognition and lexical operand requirements for
  attached operators across parser contexts without adding spellings.
- Concordia IV: make a bare tacit `=.[.field]` a key-qualified distinct
  operation. The unqualified singleton form is `=. [.field]`; versioned
  migration inserts the separating space when upgrading the old form.
- Clavis II: sort eligible compact compound column keys with one stable
  permutation and a table view. Keep successive stable passes for other
  keys, controlled execution, and layouts outside the fast-path contract.
- Contractio IV: map dyadic sequence contraction operands directly,
  retaining the strict map-before-reduce boundary without zip tuples.
- Memoria: reuse bounded canonical lexing and layout in the REPL, while
  re-reading imports and checking the current graph for each submission.
- Probatio III: prepare the economy corpus once per source form, compare
  checked semantics in-process, and measure compilation and execution costs.

## Draft 0.86 Canonica

- Admit canonical syntax across the CLI, REPL, imported modules, and Rust
  checking, formatting, and execution. The historical CLI flag and
  environment override no longer enable execution.
- Convert supported older source explicitly with `migrate --from VERSION
  --to current`. Add `--graph` to review changed import candidates.
  Migration does not execute code or write files. The [migration guide](docs/migration.md)
  lists supported profiles, intermediate conversion targets, and the
  pinned tool for historical execution.

## Draft 0.85 Oeconomia

- Add [12 executable workload pairs](https://github.com/roelchristian/flux-lang/blob/b174e44e76b60b4f2216bdaf46ddd76be99978f7/benchmarks/oeconomia/report.md) comparing canonical and expanded syntax, with token, nesting, binding, and construct counts. Outputs agree in both execution modes. No new syntax.

## Draft 0.84 Notatio

- Admit scoped `%%/N` definitions with explicit exports, import aliases, reification, and approved derivatives. No change to percent primitives, Historical tokenization, precedence, or associativity.

## Draft 0.83 Clausula

- Define a callable with offside pattern clauses. Arity defaults to unary; multiple operands require an explicit arity. Existing checked matching preserves exhaustiveness, recursion, and clause order.

## Draft 0.82 Elevatio

- Lift lexically known callables using attached `@` in direct, tacit, and reified forms. Lower to existing map and N-ary applicative operations, preserving Cartesian order, failure behavior, and explicit action execution.

## Draft 0.81 Clavis

- Attach selector keys to sorting, grouping, stable first-key distinct, and shared-key joins. Sort compound keys lexicographically; keep structural key equivalence, separate key operands, and relation evaluation order.

## Draft 0.80 Structura II

- Lift tacit tuple and record products without evaluating explicitly reified function fields. Project nested records and apply ordered immutable edit bundles; reject duplicate or overlapping paths.

## Draft 0.79 Contractio III

- Attach checked unary or dyadic maps to ordered reductions in direct, tacit, or reified form. Sequences retain strict map-before-reduce order and equal-length pairing; dense axis pairs use generic mapping and optional seedless reduction, or the established numeric `+/*` contraction.

## Draft 0.78 Derivatio

- Derive reduction and inclusive scan from checked binary callable names in direct, tacit, and reified forms. Dense reductions support qualified axes; scans preserve shape along one explicit axis. Existing arities, seeded scans, intrinsic identities, and Historical admission are unchanged.

## Draft 0.77 Potestas II

- Check finite host requirements for one explicit force of a plain, Optional-aware, or Result-aware action, not for constructing it or forcing a returned suspension.
- Bind whole effect-row variables on explicit plain Action parameters of direct root declarations. Check unions at known calls and stay conservative for opaque or unqualified actions.
- Share classification with runtime guards without granting authority. Interfaces and the REPL expose checked bounds.

## Draft 0.76 Forma IV

- Check bounded nested addition and multiplication in result extents, preserving authored arithmetic order, checked indexing, and budgets.
- Allow up to eight independent leading frame names per callable. Repeated names require an exact match; one explicit `broadcast` relation can link two input frames and a fresh output frame without broadcasting values.
- Carry supported literal-axis and rank facts through known callable references, partial application, composition, and checked wrappers. Opaque or computed configurations still use runtime checks; general dependent shape equations are not admitted.

## Draft 0.75 Comprehensio IV

- Dense comprehensions preserve input shape or build independent Cartesian axes. Evaluate named sources once in written order; reject dependent extents and filters rather than admit ragged output.
- Replayable stream comprehensions admit dependent generation and guards with bounded, depth-first consumption. Strict sequences retain their materialization barriers.
- Lower contextual generators to checked bind and the projection to contextual introduction, preserving failure, absence, and suspension.

## Draft 0.74 Traversatio IV

- Traverse and collect dense arrays in a deterministic context, preserving shape and logical row-major order even for strided views.
- Admit checked nominal traversal effects through sealed Optional or Action carriers. Native order and deferral are preserved; an Applicative declaration alone grants no traversal effect, scheduler, or implicit force.

## Draft 0.73 Genera II

- Contextual methods on kinded owners can require evidence from fixed unary constructor parameters. Concrete operations check the selected method; a polymorphic capability includes all prerequisite roles. Constructor selection stays static.
- Register OptionalT, ResultT, ReaderT, and StateT with their ordering and early-exit policies. Compose gains Applicative, not Monad; WriterT keeps an explicit witness. Ordered traversal effects remain native in this draft, and wrappers do not force actions.

## Draft 0.72 Consolidatio II

Reconcile the release manifest, CLI banner, and reference without adding
syntax or changing evaluation. The Brevitas changes consolidated here:

- **B.01 Abstractio II:** implicit callback references and scoped sections; `@@N` takes 2–64 operands in tuple-spreading order.
- **B.02 Compositio II:** unary tacit and contextual bind pipelines (`|> =>`, `|>> =>`). Explicit `| =>` still uses `$`; actions still require `!`.
- **B.03 Forma III:** rectangular literals (`[|`) and compact dense and shape-refined types (`[|a]`, `[|a | DIMS]`).
- **B.04 Axes:** literal axis and rank qualifiers; named operations still accept computed configurations.
- **B.05 Structura II:** attached projection paths, checked immutable updates, and record puns.
- **B.06 Relatio:** shared keys for inner and left equijoins, and ordered group summaries.
- **B.07 Fluxus III:** shared eager, lazy, and deferred spellings with unchanged materialization and effect boundaries.
- **B.08 Monas V:** counted applicative lifting and explicit composed-action contexts; retain ordered suspension semantics.
- **B.09 Testimonia IV:** owner-scoped nominal registrations and `| _` inference. Methods name checked local callables and publish evidence in exported interfaces.
- **B.10 Concordia III:** compact exports, bare registered namespace imports, canonical examples, and manual migration guidance for changed lexical boundaries.

## Draft 0.71 Probatio II

- Check observable nominal Functor, Applicative, Monad and traversal
  laws in ordinary and strict HIR execution, both with and without
  optimization. Provide paired benchmark controls for direct, generic
  and built-in dispatch. A law test grants no optimizer permissions.

## Draft 0.70 Traversatio III

- Add owner-defined Foldable and Traversable methods with checked source
  identities. Generic and reified folds, traversal and collection can
  use these methods; ordered effect evidence stays separate. The
  registered tree example demonstrates absence and action ordering.

## Draft 0.69 Genus II

- Allow a nominal owner to designate one varying payload slot. Lexical
  owner, slot and unchanged fixed arguments jointly identify the
  constructor. Reject invalid or inconsistent owner arities independently
  when admitting HIR.

## Draft 0.68 Monas IV

- Allow a checked owner-local Bind method after Applicative, including
  direct, reified and generic bind and Kleisli composition.

## Draft 0.67 Testimonia III

- Add an owner-and-role registry for nominal contextual methods and
  independent Applicative signatures. Abstract traversal uses the
  separate `traversal` effect constraint in place of `applicative`;
  concrete built-in traversal is unchanged.

## Draft 0.66 Nexus I

- Independently derive the root callable closure needed by contextual
  witnesses. Only checked callable shells install early. Root value
  captures are rejected and eager initialization order stays intact.

## Draft 0.65 Concordia II

- Use canonical syntax by default across the CLI and Rust embedding.
  Historical input remains available through explicit compatibility
  APIs. Migration intentionally admits historical source.

## Draft 0.64 Consolidatio

- Use one language-release manifest for the embedding constants and CLI
  banner, independently of the Cargo package version. Check the
  advertised README, reference, and changelog labels in CI.
- Reconcile the reference’s constructor-head and contextual capability
  tables with the six built-in monadic contexts and source-declared
  nominal Functor instances.

## After Draft 0.63

- Structura: use independent checked `foldable` or `traversable` source
  evidence and `applicative` effect evidence for ordered folds, traversal,
  and collection. Optional, Result and Sequence supply structural evidence.
- Fides: let the owner of a unary nominal type register one independently
  checked map method. Direct, reified and constructor-polymorphic mapping
  use that same lexical instance, including through aliases.
- Optimization: add a reproducible benchmark suite; avoid copying
  enclosing inference scopes and allocating temporary closed types at
  dispatch. Isolate contextual HIR admission without relaxing validation.

## Draft 0.63 Algebra II — Contractio

- Add source-library semiring dot products, matrix multiplication, and
  general dense contraction. Validate the axes and shape before invoking
  witness methods; visit products and sums in their specified order.
  Leave builtin numerical contracts unchanged.

## Draft 0.62 Algebra II — Anulus

- Add explicit group, semiring, ring, and field witnesses and ordered
  scalar algorithms. Supply natural and Boolean semirings, an integer
  ring, and a rational field with optional reciprocal.

## Draft 0.61 Algebra II — Monoides

- Add explicit semigroup and monoid witnesses for ordered reductions
  and scans, pure Writer logs, and accumulating Validation errors.
  A witness supplies types, not optimiser permission to reassociate.

## Draft 0.60 Effectus II — Transformatio

- Add source modules for Reader and State, including both observable
  orders of state and typed failure, and explicit Optional and Result
  transformers over a checked outer context.

## Draft 0.59 Effectus I — Contextus

- Add explicit `actres[e,a]` and `actopt[a]` composed-action contexts with
  short-circuiting symbolic and generic operations, recovery, and
  explicit lift, wrap, and unwrap boundaries. Ordinary actions that
  return an optional or a result keep their existing semantics.

## Draft 0.58 Monas III — Traversatio

- Extend ordered traversal, collection, and seeded folds to finite
  Optional and Result source structures. Preserve their structural
  absence or failure separately from the selected effect. Provide a
  finite binary-tree source library.

## Draft 0.57 Monas III — Testimonia

- Add checked `functor`, `applicative` and `monad` qualifiers for unary
  constructor variables. Select concrete operation identities or lexical
  constructor evidence at checking time, not by runtime value dispatch.

## Draft 0.56 Monas III — Genus

- Quantify over unary type constructors with checked `~m[~a]` annotations.
  Preserve constructor identity, kind separation and fixed Result errors
  through scheme instantiation, module interfaces and execution.

## Draft 0.53 Monas II

- Add checked contextual introduction with `@1` and ordered Cartesian
  sequence collection and traversal with `@//` and `@>/`.
- Add lazy optional fallback and folds, single-layer contextual joins, and
  binary lifting for optionals, results, sequences, and suspended actions.
- Check contextual signatures consistently and test effect order, recoverable
  errors, strict construction, and resource failures across execution modes.

## Draft 0.52 Textus

- Textus I: Permit direct UTF-8 in string and character literals and in comments; keep the program grammar ASCII and require escaping bidi controls.
- Textus II: Add paired-hash raw strings and indentation-aware triple-quoted literals; migrate formerly compact cardinality at the lexical boundary.
- Textus III: Add checked string concatenation with `+` and ordered linear concatenation of a sequence of strings with `+/`.
- Textus IV: Add checked scalar interpolation in inline and multiline strings; expressions run once and in source order inside a pure boundary.
- Textus V: Add first-class callable formatting literals with checked scalar holes, including indexed argument reuse.
- Textus VI: Add bounded width, alignment and precision options for callable formatting literals.
- Textus VII: Add explicit grapheme segmentation and Unicode normalization without changing the scalar indexing or equality of strings.

## Draft 0.51

- Machina V: Specializes checked count and ordered integer sums over admitted sequence neighborhoods without changing resource or callback order.

## Draft 0.50

- Numerus II: Makes lexical input binding diagnostics consistent and uses inferred tacit arities in canonical examples.

## Draft 0.49

- Abstractio: Normalizes anonymous contextual callbacks and prefers general tacit abstraction over a dedicated window modifier.

## Draft 0.48

- Vicinitas: Adds checked prefix, suffix, and disjoint block application over ordinary sequences.

## Draft 0.47

- Vicinia: Adds ordered sequence-window application, reusable unary window transforms, and qualified dense-array window maps.

## Draft 0.46

- Numerus: Infers tacit arity from lexical evidence, adds independent positional holes, and offers checked migration from pre-Numerus code.

## Draft 0.45

- Constantia: Consolidates canonical spelling and provides syntax-aware migration from Ordo 0.41.

## Draft 0.44

- Compositio: Adds statically checked Kleisli composition and collection for the supported concrete contexts.

## Draft 0.43

- Tensor II: symbolic shape, form, dot, matrix multiplication, and contraction with unchanged checked array contracts.

## Draft 0.42

- Signa: short canonical function modifiers, a shared modifier catalogue and checked migration from Ordo.

## Between Drafts 0.41 and 0.42

- Nexus: checked scalar square root, logarithms and exponential; pure typed CSV
  codecs sharing the file format without external I/O.
- Monas: add explicit bind and traversal for actions that stop at the first typed
  failure, without changing ordinary action composition.

## Draft 0.41

- Ordo: check canonical offside syntax by default, reserve semicolons,
  construct records using indentation, and use commas for compact data.
  Migrate eligible historical sources without evaluating or changing them.

## Draft 0.40

- Concordia: make unary tacit arity implicit where unambiguous, add compact
  anonymous tacit callbacks, and define canonical operator boundaries.
  Migrate safe builtin aliases with lexical validation.

## Draft 0.39

- Machina IV: fuse admitted dense maps and ordered reductions; specialize checked scalar callbacks while preserving source diagnostics, exact domains, and logical work.

## Draft 0.38

- Fluxus: add typed, replayable lazy streams with exact ranges and checked
  unfolds, no-overpull take, incremental folds, bounded batches, and explicit
  materialization. Stream callbacks do not implicitly force effects.

## Draft 0.37

- Forma: optional rank and dimension contracts for arrays, symbolic shape relations, static diagnostics, and checked guards at dynamic callable boundaries.

## Draft 0.36

- Operatoria: symbolic checked contextual application, binding and traversal, plus reusable modifiers for argument order, iteration, rank, and outer products.

## Draft 0.35

- Universalia: checked explicit interface records, container/result parameters, and polymorphic exact division without dynamic overload lookup.

## Custodia (after Draft 0.34)

See [runtime policy](docs/implementation.md#runtime-policy) for the current
limits and profiling interface.

- Custodia IV: cumulative script I/O caps, bounded printing, host deadlines
  and one-run resource profiles without changing the phase timing protocol.
- Custodia III: share logical work across execution paths, with weighted wide
  arithmetic and scratch admission, structural comparison, text and sorting.
- Custodia II: reclaim proven non-escaping activation frames, detach admitted
  root-only captures, and track lexical storage under an independent frame cap.
- Custodia I: retain runtime allocation leases across aggregate values, wide
  exact numbers, strings, and row-backed or extracted table data. Copies are
  charged independently; aliases and views share their backing charge.
- Consolidate project documentation without changing the language or examples.

## Draft 0.34

- Structura: parameterize nominal records, use eligible records and sums as
  dictionary keys, construct ordered dictionary literals, and match sequence
  prefixes. The `rec` namespace adds checked immutable field accessors and
  disjoint structural row transformations.

## Draft 0.33

- Contextus: map, apply, bind, collect and traverse in checked concrete
  contexts. Action operations build suspensions; effects still require
  explicit execution.

## Draft 0.32

- Fundamenta: drive checked user calls in true tail position without
  accumulating ordinary return frames; preserve operand and failure order.
- Track lexical frame storage and selected shared aggregate payloads, and
  add opt-in host cancellation outside language-level result recovery.

## Draft 0.31

- Tensor: add checked dyadic rank mapping, explicit stacking, ordered
  axis-list reductions and contractions, immutable gather and scatter,
  and shared array windows with valid convolution.

## Draft 0.30

- Calculus: use expected types to disambiguate supported numerical and
  collection operations, including through composition. Defer supported
  first-class overloads through monomorphic partial applications when a
  later use settles the checked type. Syntax, value restriction, and
  execution order are unchanged.

## Between Drafts 0.29 and 0.30

- Add `name/N =>` for directly callable tacit bodies, grouped and vertical
  prefix application, bare identity, constant branches, contextual
  collection operators, and multi-branch tuples and composition. Refresh
  the example corpus without changing its expected outputs.
- Add scoped indentation with `=>` and indented definition bodies. Use it
  throughout the public examples; keep explicit computational delimiters
  available for existing programs.
- Extend `@:` to optionals and results; add `^0`, `^1`, `^+` and
  `res.bind` without implicit effects or changing retired `@>`.
- Canonicalize zip as `*.`, power as `**`, and square root as `math.sqrt`,
  retaining compatibility aliases and documenting compact-token migration.
- Infer local declarations in dependency order so polymorphic forward calls
  work without changing lexical capture, initialization or effect order.
- Retire the original checker and interpreter and their opt-in `legacy-oracle`
  Rust feature and API. The CLI, checked Rust entry points and Flux programs
  keep their existing semantics.

## Draft 0.29

- Instrumenta: transactional native REPL, editing and completion, checked
  inspection and documentation, bounded value previews, and phase timings.
  Ordinary script evaluation and output are unchanged.

## Draft 0.26

- Tabula II: typed deferred queries, grouped and partitioned analytics,
  stable outer/cross/as-of joins, typed reshaping and bounded binary I/O.

## Draft 0.25

- Machina III: verified multi-input packed numerical plans and ordered
  final-axis fusion, faster ordered packed contractions and strided
  reductions, and opt-in numerical inspection and metrics.

## Draft 0.24

- Statistica: exact and real summaries, weighted and time-series statistics,
  distribution queries, explicit reproducible random streams, QR regression
  and classical or bootstrap inference. Existing prelude statistics remain
  available; the expanded API is qualified.

## Draft 0.23

- Tabula: typed column storage, shared views and projections, and direct typed
  CSV decoding alongside the row-backed reference path. Add
  `df.sort`, `df.concat`, `df.take`, and `df.drop`.

## Draft 0.22

- Algebra: exact linear systems and determinants, real matrix factorizations
  and least squares with typed `linerr` failures, and finite binary64
  complex scalars (`cx`).

## Draft 0.21

- Machina II: direct packed range construction, checked fusion of selected
  total operations, and expanded packed maps and reductions.

## Draft 0.20

- Architectura: reorganize the compiler, runtime, and native library inside
  one crate; isolate the legacy oracle. Public Rust imports remain unchanged.

## Draft 0.19

- Machina: packed dense arrays, immutable views, checked kernels, and
  configurable host budgets with generic typed execution available.

## Draft 0.18

- Mathesis: expand `math` and add `poly` and `num` for polynomial
  arithmetic and bounded numerical methods.

## Draft 0.17

- Add suspended `!^{ ... }` blocks with implicit unit and propagation from
  immediate unit-result action statements.

## Draft 0.16

- Add explicit-arity tacit blocks `&{N: ... }`, independent argument
  projections, generalised forks, and lexical captures.

## Draft 0.15

- Dense arrays join the ordinary numeric and collection algebra; add
  `form`, `dim`, explicit axis operations, and exact contractions.

## Draft 0.14

- Adopt `[:`, `:]`, `sect`, `,.`, and `|:` for sequence operations;
  keep their legacy aliases. Add optional seedless left reduction `@/`.

## Draft 0.13

- **Breaking:** type variables use adjacent tildes (`~a`, `~row`),
  replacing apostrophes. Character literals and tilde operators are unchanged.

## Draft 0.12.1

- Add callable `name/arity` headers. Ordinary function values still use `@`.

## Draft 0.12

- Add dense arrays, broadcasting, rank mapping, scans, windows, indexing,
  and stable grade and permutation.

## Draft 0.11

- Add explicit open row variables and schema-preserving table transformations.

## Draft 0.10

- Add parameterised recursive nominal sums and exhaustive prefix matching.

## Draft 0.9

- Stabilise syntax identities and validate typed HIR; tighten the value
  restriction. Consolidate the language reference.

## Draft 0.8

- Add hierarchical formatting and token-preserving `flux fmt --check`.

## Draft 0.7

- Add tacit algebra and a checked public example corpus.

## Draft 0.4 through 0.6

- Establish typed HIR, constraint inference, recoverable errors, local
  modules, exact numerics, typed CSV/JSON, and ordered relational joins.
