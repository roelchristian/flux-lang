# Flux changelog

Current rules: [language reference](docs/specification.md). Early drafts, plans,
reviews, and measurements survive in the [pinned archive index](https://github.com/roelchristian/flux-lang/blob/7562ea9f8b3048f92ce858d7646409f69f977d50/docs/archive/README.md).
For later snapshots, use the [reference history](https://github.com/roelchristian/flux-lang/commits/main/docs/specification.md).

## Draft 0.85 Oeconomia

- Add twelve paired executable workloads that compare canonical and
  expanded syntax across arithmetic, arrays, relational processing,
  recursion, contextual composition, effects, and structural edits.
- Check output equivalence in both execution modes and record authored
  tokens, nesting, bindings, and construct families. Add no punctuation.

## Draft 0.84 Notatio

- Admit the scoped canonical `%%/N` callable, including explicit
  exposure, import aliases, reification and approved derivatives.
- Keep primitive percent operators and Historical tokenization unchanged.
  Symbolic definitions introduce no precedence or associativity rules.

## Draft 0.83 Clausula

- Define a callable through offside pattern clauses, with one name,
  unary by default or explicit arity for multiple operands.
- Lower through existing checked matching and lexical scopes; keep
  exhaustiveness, recursion, and written clause order.

## Draft 0.82 Elevatio

- Lift lexically known functions with an attached `@` via existing
  checked map and N-ary applicative application. Support direct,
  tacit and reified usage without implicit execution.
- Keep original application, Cartesian ordering and failure policies.

## Draft 0.81 Clavis

- Attach selector keys to checked sorting, grouping, stable first-key
  distinct, and shared-key joins. Composite sorting is lexicographic;
  composite equivalence keys retain existing structural hash semantics.
- Keep the original separated operands and relation evaluation order.

## Draft 0.80 Structura II

- Lift tuple and record products in tacit bodies while preserving an
  explicitly reified function as data.
- Project nested record structures and perform ordered bundled immutable
  replacement or transformation. Reject duplicate and overlapping paths.

## Draft 0.79 Contractio III

- Attach a checked unary or dyadic mapping to an ordered reduction,
  preserving the strict sequence mapping barrier and equal-length pairing.
- Pair explicit dense axes with a generic mapper and optional seedless
  reducer, or retain the numeric contraction for `+/*`.
- Keep direct, tacit, and reified forms tied to the same checked operations.

## Draft 0.78 Derivatio

- Attach reduction and inclusive scan to checked binary callable names,
  in direct expressions, tacit bodies, or reified function values.
- Support ordered seedless reductions across qualified array axes and
  inclusive shape-preserving scans along an explicit array axis.
- Preserve existing declaration arities, seeded scans, intrinsic reduction
  identities, and historical admission.

## Draft 0.77 Potestas II

- Independently check finite host requirements on plain and clearly
  distinguished optional- and result-aware action returns. A declared bound
  concerns one explicit force, not construction or a returned suspension.
- Bind whole effect-row variables on explicit plain Action parameters of
  direct root declarations. Prove result unions and specialize known calls;
  keep opaque and unqualified requirements conservative.
- Share native requirement classification with runtime guards. Static
  checks convey no authority. Interfaces and REPL inspection expose
  admitted declaration bounds.

## Draft 0.76 Forma IV

- Allow bounded nested addition and multiplication in computed result
  extents. A computed contract still checks returned shapes using
  authored arithmetic order, checked indexing, and existing budgets.
- Bind up to eight independent leading frame names per callable. Reusing
  a name requires an exact match; distinct names imply no relationship.
- Allow one explicit `broadcast` relation between two direct input
  frames and a fresh result frame. It checks trailing-axis compatibility
  and the returned frame without broadcasting any value itself.
- Retain supported literal-axis and rank facts through known callable
  references, partial application, composition, and checked wrappers.
  Opaque or computed configurations retain their existing runtime
  checks; Forma IV does not add general dependent shape equations.

## Draft 0.75 Comprehensio IV

- Dense comprehensions preserve an array's shape or construct independent
  Cartesian axes. Named source expressions run once in written order;
  dependent extents and filters are rejected rather than made ragged.
- Replayable stream comprehensions admit dependent generation, guards and
  bounded consumption in depth-first order. Sequences still materialize
  at their original stage boundaries.
- Contextual comprehensions lower named generators to checked bind and
  their final projection to contextual introduction. Result failure,
  Optional absence and Action suspension retain their contracts.

## Draft 0.74 Traversatio IV

- Traverse or collect dense arrays with a concrete deterministic context,
  preserving the source's shape and visiting logical cells in row-major
  order, including in transposed or otherwise strided views.
- Admit explicit, checked nominal ordered traversal effects over a sealed
  Optional or Action carrier. Their order and deferral come from the
  corresponding native kernel; an Applicative alone is not enough.
  No scheduler or implicit forcing is introduced.

## Draft 0.73 Genera II

- Extend existing nominal registrations so mapping, introduction,
  application, bind, folding, and traversal methods on kinded owners
  can require evidence from fixed unary constructor parameters. A concrete operation checks
  the selected method's requirements; a polymorphic capability admits
  the entire class, including its prerequisites.
- Register the OptionalT, ResultT, ReaderT, and StateT source-library
  wrappers. Application and bind retain the order and early-exit rules
  of the chosen transformer. Generic Compose gains Applicative, not
  Monad. WriterT still takes an explicit monoid witness.
- Constructor selection is static. Only the existing native contexts
  satisfy the ordered traversal-effect capability; wrapping or naming
  a suspension does not execute it.

## Draft 0.72 Consolidatio II

- Reconcile the release manifest, CLI banner, and language reference with
  the merged Brevitas programme. The consolidation itself adds no
  syntax or evaluation rules.
- **B.01 Abstractio II:** admit lexical callback references and scoped
  sections in registered operand positions; `@@N` applies a first-class
  function to 2–64 operands with tuple-spreading order.
- **B.02 Compositio II:** add unary tacit pipelines with `|> =>` and
  contextual bind pipelines with `|>> =>`. Explicit `| =>` stages
  still use `$`; an Action is still executed only by `!`.
- **B.03 Forma III:** write rectangular dense literals with `[|` and
  dense or shape-refined types with `[|a]` and `[|a | DIMS]`.
- **B.04 Axes:** attach literal axis and rank qualifiers to selected
  operators; keep named array operations for computed configurations.
- **B.05 Structura II:** add attached projection paths, typed immutable
  updates, and structural record puns.
- **B.06 Relatio:** share a key in inner and left equijoins and compute
  one ordered summary per table group.
- **B.07 Fluxus III:** share selected eager, lazy, and deferred operator
  spellings without moving materialisation or effect boundaries.
- **B.08 Monas V:** write counted applicative lifting and explicit
  composed-action contexts; preserve ordered, suspended action handling.
- **B.09 Testimonia IV:** group nominal registrations by owner and
  request inference of constructor-context qualifiers with `| _`.
  Methods still name checked local callables and publish evidence in
  exported interfaces.
- **B.10 Concordia III:** accept compact export lists and document bare
  registered namespace imports. Update canonical examples and give
  manual migration guidance for changed lexical boundaries.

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
