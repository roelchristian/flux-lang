# Consummatio execution remediation

This records implementation and independently reproduced engineering
evidence after the initial qualification foundation. Release verdict remains
**NO-GO**. All observations refer to the named working-tree binaries or
immutable engineering snapshots, not an accepted release candidate. The
production default and acceptance thresholds are unchanged.

## Native force stack footprint — D-B03

Two existing tests failed on both the initial working tree and clean
`b174e44`: `plain_action_cohort_owns_nested_forces_and_action_valued_returns`
and `nested_forces_preserve_first_logical_depth_and_work_faults`.
The monolithic `primitives::core` retained approximately 19 KiB of debug
stack per force, including unrelated collection/numeric temporaries.

`core` now performs its original validation, work charge and native
pre-dispatches in their original order, then dispatches Execute before
entering the separate non-inlined value-operation match. Its measured
pinned-Rust debug frame is approximately 1.8 KiB. The 384 KiB native safety
guard remains unchanged. Both exact failing tests now pass, including the
depth/work sweep; independent tail-execution and callback-frame suites also
pass. General continuation closure remains open.

```sh
cargo +1.85.0 test --locked --features backend-audit --lib \
  plain_action_cohort_owns_nested_forces_and_action_valued_returns
cargo +1.85.0 test --locked --features backend-audit --test data \
  nested_forces_preserve_first_logical_depth_and_work_faults
```

## Ordinary startup, invocation and force — D-B02, D-B03, D-B06, D-B08

Startup no longer imposes a second source-construct whitelist on otherwise
verified ordinary instructions. It still independently checks publication
order, lexical reads, operands, types and returns. Native leaf admission
uses the existing execution contract: runtime availability, exact arity,
closed checked types, scalar lift policy, purity and NoCallbacks.
Callback-taking operations do not qualify merely because they are pure;
source-sensitive constructor rewrites keep their existing certificates.

Complete action images independently enumerate their named, scoped,
anonymous and suspended authored bodies. Dynamic user invocation resolves
the live descriptor to an independently verified same-image body and uses
the existing VM call/return stack. Exact producer-flow certificates remain
optimizations. Generic authored suspension forcing uses the same checked
body lookup and force-return stack; it does not enter recursive HIR.
Ordinary generic and constructor-headed calls now retain source-owned
lexical evidence, including variables absent from an escaping closure's
signature. Native and higher-kinded methods remain explicit obligations
where their continuation contracts are not covered.

The permanent fixtures in `tests/fixtures/consummatio` cover Optional eager
values, global captured closures, aggregates, computed action factories and
repeated forcing. Tests compare every logical-work cutoff, controlled
cancellation after host effects, exact failures/source spans, host grants,
raw readmission and complete empty strict reference traces.

The canonical standalone embedding probe now completes under explicit VM
at both optimizer policies with all five expected audit records and zero
HIR, fallback, unsupported or refused-reference entries. This includes
source, prepared, readmitted, authority-denied, repeated-force and controlled
cancellation scenarios. It is engineering ingress evidence, not a release
receipt or whole-language closure.
These are base ownership observations. Later phase-3 replay of the full
existing `embedding_case` contract exposes missing source/prepared/admitted
API, authority-guard and cancellation witnesses. Client assertions and five
clean rows alone do not discharge D-B08; the complete ingress contract
remains unqualified until actual event provenance is measured.

## Historical oracle and generated compositions — D-B06

The existing typed generator optionally evaluates the independent pinned
HIR oracle, with an exact clean locked build receipt, revision and binary
digest. It does not send modern backend/audit flags to that historical
binary. Historical frontend rejection is an unqualified subset row; equal
frontend failures cannot pass semantic qualification. Comparisons retain
raw representations, ordered output, diagnostics, logical work and I/O.

A clean pinned Rust 1.85 release build of
`a507ce80dda58cb3b24b459bd1ca180fdb25e5f6` was independently built. All 48
default generated sources were admitted by it; both optimizer policies
produced no historical/current-HIR discrepancy. Three permanent composed
startup regressions also matched historical HIR, current HIR and strict VM
under ordinary and 8/32-work limits. These are bounded corpus observations;
the tool retains its other unqualified dimensions.

Before generic native Map scheduling, 282 of 288 generated observations
passed; six failed solely on one empty-sequence closure-map program.
The immutable phase-2 engineering release, SHA-256
`dbacc6c92ac6278a34d0a444fdcc528478d8d96afa07923fcd7943200b936f04`,
subsequently passed all 288 three-arm observations: historical HIR,
same-revision HIR and strict VM, both optimizer policies, with ordinary
and 8/32-work limits. Its mandatory inventory owned 17 of 19 workload
families under both policies; reconciliation and deferred ordering remained
refused. Its embedding probe had five clean strict records per policy.
These are archived engineering observations, not results for later source
or an accepted release candidate. Full records are in
`/tmp/consummatio-phase2-evidence-summary.json`.

## Repeated executable lowering — D-B07

An entirely accepted startup image now retains the body emission used to
discover its call graph. It still runs dependency/capture checks and
independent verification. Partial images preserve rejection and relocation;
only the first missed body can be retried after clearing tentative pools.
Current-owner code and site ranges keep call/capture attribution separate.
Tests compare the entire resulting image to the original two-pass lowering,
including provenance, constants, sites and signatures, and prove one body
emission per retained function instead of two.

Immutable before/after release snapshots differing only in this lowering
method produced identical accepted-workload output, work and audits. Direct
lowering distributions decreased, but end-to-end observations varied in
both directions, including unaffected controls. Pinned same-binary A/A
noise floors exceeded the frozen 3% ceiling. No latency improvement,
performance parity or release qualification follows from these timings.
Cold CLI admission still includes multiple lowering and verification
attempts and remains a material cost obligation.

## Descriptor-pool bound — D-B11

Independent adversarial review found that constants and call sites were
bounded by the number of unique HIR nodes. Complete function bodies and
independently owned match arms legitimately duplicate those operations,
so a three-level Boolean match could print `1` under HIR while VM admission
failed with `E0300: unsupported module dimensions or startup`. The clean
baseline reproduced the same defect. A minimal source is:

```flux
choose(x:b):z := ?= x =>
    0b : ?= x =>
        0b : ?= x =>
            0b : 1z
            1b : 1z
        1b : ?= x =>
            0b : 1z
            1b : 1z
    1b : ?= x =>
        0b : ?= x =>
            0b : 1z
            1b : 1z
        1b : ?= x =>
            0b : 1z
            1b : 1z
!^ =>
    ! print (choose 0b)
```

Pool dimensions now follow emitted instruction count and the existing
MAX_CODE bound. Every entry must still be consumed by a source-checked
instruction. Nested-match regressions and oversized/unused/forged-pool
negative tests are required before accepting this remediation. Its named
register entry remains open pending integrated qualification.

## General callback scheduling and inert values — D-B02–06

The shared native demand protocol now returns authored computations to
VM-owned call frames instead of invoking recursive HIR. Implemented
consumers include ordinary Seq/Table/Dict Map, Optional/Result Map,
SeqBind, eager Filter and Sort, the six equijoins, linear stream stages and deferred
query ordering. Callback preparation, argument/result guards and native
continuation custody are checked separately. An empty collection does not
prepare or invoke its callback; a failing callback factory still fails
before the consumer is entered. Immediate native results and partial
applications use the same scheduler handoff.

Strict VM can construct streams over abstract element types in ordinary
generic functions. The same checked stream signatures apply to direct
calls and first-class references. The constructor retains plans and
callbacks for later demand. A shared fixture composes generic sources,
zip across different element types, concat, interleave, mapping, and
slicing at startup and at entry. A zero-length take consumes no callback.

Generic query functions can construct plans over an abstract row. The
constructor checks operand and result types and requires each available
layout to match the checked type. First-class constructors specialize
their layout from the checked invocation. Source and row-preserving
stages retain the live input layout. Qualification covers named and
positional rows, empty materialization, distinct, projection, and joins
between independently quantified row types.

A named function can also construct and consume query plans over a
residual record row when its checked formals establish the row and its
excluded fields. Direct calls and local query references share this
proof. Source and row-preserving stages retain the live layout, including
typed empty tables. Qualification checks materialized cardinality,
projection and joins, and the work and cancellation boundaries of a
faulting sort key.

A returned closure can also use a residual row from its enclosing
callable. The image records the lexical owner of each inherited row
separately from ordinary type evidence. Entry checks that the retained
frame supplies the concrete row and that any row fitted for the
invocation has the same fields and types. This supports local query and
table operations inside nested closures and callbacks, even when the
closure returns a scalar.

Generic stream collection supports Sequence, Range, Repeat, Iterate,
Unfold, Zip, Concat, Interleave, and dependent FlatMap sources with
Map, Filter, TakeWhile, Take, Drop, Batch, Window, and Scan stages.
The graph cursor verifies callbacks in a generated child against the
active image before opening it. The dependent depth check remains ahead
of child preflight. Direct stream fold and foldwith calls reuse that reader
and the checked two-stage return, including when the prefix executes an
authored body. First-class fold references can saturate through checked unary application.
Tuple application of immutable fold references and their verified partials
uses the same continuation after evaluating the operand tuple. The complete native scheduler also retains the outer demand and its result
scope while a saturated fold reference executes as its callback. A complete image can also resolve callable parameters and retained values
at each tuple application stage. The whole tuple is evaluated before its
first application, and callback returns use the verified tuple destination.
A terminal authored application transfers the current VM frame when the
return proof permits it and retains ordinary guarded-return semantics.

Complete images use ordinary generic calls for declarations with checked
constructor constraints. A returned closure retains its factory's lexical
constructor evidence and uses it for contextual injection and forwarded
calls. The contextual closure fixtures exercise Result and Sequence
instantiations in both eager startup and action bodies. The narrower Preview
witness path remains available for mixed execution.

Lexically witnessed Action Functor mapping constructs an inert context
plan with the verified map origin. Forcing it checks the retained callback
against the active image, then uses the context cursor for the source
action and the callback. The same suspension can be forced repeatedly. Ordinary act.map and
act.bind also accept typed callable and Action parameters in complete
images. The context cursor checks the Action returned by bind before
forcing it. Other Action operations, authored nominal methods, and Action callbacks
that start a nested native terminal still need separate coverage.

Generic query materialization also covers Project, Filter, Join, and
Aggregate alongside Source, Limit, Distinct, Sort, Reshape, and Window.
The owned query path supports profiling, and verified plan descriptions
can be returned without materialization. These changes leave the full
language coverage and controlled resource gates open.

Table row transport and structural projection preserve physical schema
and render order while permitting closed tuples, records, nominal values
and inert actions as payloads. Transporting an action or callback grants
no authority to force or invoke it. Host-action construction and host
forcing have distinct proofs; live forcing retains current effect grants,
the pre-force guard and the post-I/O cancellation poll.

The complete startup pass enumerates every authored callable and
initializer once and independently verifies exact body-key coverage,
lexical parents, source operands, order and return types. Legacy bridge
checks apply even when no specialized site was selected. Preview excludes
the new complete-image capabilities. A specialized decline is still a
real language-coverage blocker wherever generic execution is absent.

The later Filter engineering executable, SHA-256
`cf1bcd23293ceee12353cb8945561da949b187d87cb8868d16df2d6913c4f386`,
owns 18 of 19 mandatory families under both optimizer policies across
ordinary CLI, profile and phase routes. Reconciliation remains refused.
Reduced startup prefixes pass through its Filter initializer; adding
`balances := +\ variances` first reintroduces refusal. The unseeded Scan
route remains an obligation, and later record-update/output additions
must still be qualified. Raw results:
`/tmp/consummatio-filter-latest-ownership/summary.json` and
`/tmp/consummatio-filter-prefixes/summary.json`. This untimed dirty-source
debug snapshot is not release or performance qualification.

## Canonical reconciliation — D-B02, D-B04

The merge of PR 354 still refused the initializer that computes running
balances. The eager inclusive sequence scan now uses the shared VM callback
scheduler and reserves the complete prefix before the first element. The
summary's named replacements use the existing record kernels. Its checked
tuple application evaluates the bundle before binding the nine arguments to
the same callable in order.

The canonical workload matches the golden output through CLI, `profile` and
`phases` at both optimizer policies. HIR and VM profiles each report 401
logical work units. Strict audit records one scan publication and six callback
entries and returns, a complete empty reference trace, and zero static or
runtime refusals. The build with the reference dispatcher compiled out also
passes the canonical workload at both policies. The untimed debug replay
passed all 38 rows across the 19 workload families. The blocker register
still requires integrated qualification for D-B02 and D-B04.

## Lexical evidence and closed data — D-B02, D-B03

Own and inherited generic variables have distinct source provenance.
Activation resolves the nearest actual retained lexical owner and checks
captured and prepared instances; arbitrary variables are not harvested
from runtime values. Constructor-headed Map additionally proves the
class, head, fixed arguments and supported lexical method. Sequence,
Optional and Result methods are implemented. Action and authored nominal
Functor methods remain outside that route and are blocking coverage gaps.

Closed data and callable signatures use the compiler's unchanged
16,384-node/depth-128 type authority, including implicit constructor heads
and fixed arguments. Independent VM-only field-width, label-length,
depth-12 and 64-formal eligibility limits were removed. Projection offset
255 is an absent hint and uses authored-label lookup; tuple counts and
formal counts use checked representation widths. Eighteen focused tests
and shared compiler-budget parity passed, including 300-field records and
tuples, depth-100 values, long labels, 70-formal full/partial forwarding,
work/cancellation sweeps and malformed-source mutations. Runtime and
native safety limits were not increased.

This does not remove aggregate image limits: 1,025 distinct one-field
record globals remain a reproduced valid-HIR startup refusal at the
separate whole-type pool bound. See the finite register for current
counterexamples rather than the now-remediated early generic examples.
Independent probes also reproduce open-row projection, a numeric-class
constrained function and eager dense-array Map refusals. Ordinary closed
polymorphism does not qualify these row, class or traversal contracts.
Sources and raw both-policy observations are retained in
`/tmp/qualification-remaining-contract/summary.json`.

## Open-row callable evidence — D-B02

Strict composed actions can invoke checked functions with structural open
rows. Call admission verifies every fixed field and the consistency of
repeated residual rows. Definition admission permits quantified row
exclusions supplied by the fixed fields of every occurrence. Open-row
projection uses the checked label, and return specialization uses the
existing invocation evidence. Fixed fields can carry quantified value
types, including aggregate values. Differential tests cover reordered
fields, forwarding with a larger fixed prefix, indirect calls, partial
application, callback invocation, and returned rows. Additional row
exclusions and other row operations still need qualification.
Strict sequence construction compares element types by rigid structural
equivalence. A call can supply the sequence's checked record layout while
each element keeps its authored field order. Sequence projections through
open and closed callables return the same values as HIR and preserve the
order of retained records.


Open record field replacement uses the independently checked named lens
and the callback-free record kernel in strict images. The literal update
syntax passes its checked open-record operands through tuple application.
Tests cover explicit lenses, generic replacement values, retained fields
and field order, and rejection of a forged selector or residual row.
Open table projection is also exercised with distinct checked column
layouts. Strict images support `rec.then` when both lens endpoints
and their shared intermediate type agree. The composed lens can read
or update a nested field. `rec.get` and `rec.preview` support open
records. An absent optional returns immediately, and an occupied optional
retains the checked field type. Field removal is admitted when a direct
record formal establishes every row exclusion. The verifier checks the
authored selector and requires the result to keep the same residual row.
Contracts with exclusions absent from every direct record formal still
need coverage when the fixed prefixes differ.

Strict images also own `rec.over` and `rec.over_some` on structural
records. The VM locates the checked focus before calling the updater,
retains the path until the callback returns, and then reconstructs the
record. Optional absence skips invocation after evaluating the authored
operands. Tests cover nested callbacks, exact logical work, and publication
only after success. The VM tracks owned parent headers while paused,
where the synchronous HIR evaluator borrows those headers. Physical
memory qualification remains open.

Strict images own `rec.merge` for disjoint closed rows and for an open
row combined with a closed empty row. The shared record kernel retains
the actual left-then-right layout and charges work before publishing the
new record. Checked eager initializers use the same admission proof as
action bodies. A unary callable can also merge a nonempty closed prefix
with its direct open-record formal. Admission checks that the input and
return share the same residual, that the return's fixed labels establish
the complete exclusion set, and that the merge uses that formal. Before
the kernel publishes a value, the VM checks the two physical layouts for
overlap. Other producers of open right operands still need an exclusion
proof.

Eager `df.select` reuses the deferred query projection cursor and the
checked callback scheduler. The verifier checks the row signature against
the input and output tables and ties the result to its checked layout.
An empty table retains that layout without invoking the mapper. A mapper
fault leaves the partially built output unpublished. The existing pure
column projection is available under the same optimizer policy, and
`df.schema` reads the native result schema without forcing a callback.

Strict `df.dropna` uses the same callback scheduler as boolean table
filtering. The verifier requires an optional-returning callback on the
input row and an unchanged result table type. An occupied result keeps
the original row, and an absent result skips it. Successful publication
uses the live input layout, even after every row is removed. A callback
fault leaves the result unpublished.

Verified `df.fill` and `df.present` reuse the callback-free native
sequence kernel. The verifier requires the optional input payload to
match the result item type and, for `df.fill`, the replacement type.
Both operations preserve authored operand evaluation, ordering, and
payload representation in eager initializers and callable bodies.

Verified `df.describe` uses the shared table inspection kernel. The
verifier requires the checked five-column result type and its exact
layout. The kernel reads the live input columns, preserving named and
positional order and the existing row counts, missing counts, and means.
An empty input still produces one description row per declared column.

Ordinary VM startup accepts a sequence of closed named records whose
field types agree by label. Lowering and verification check the same
relation while retaining the authored record construction order. The
existing table constructor reads the declared schema, and materialized
row values keep their authored field order. This also covers reordered
table literals consumed immediately by an eager description.

Verified generic callable images can carry a table whose row is a type
variable. Template admission uses a structural row witness, and the
signature matcher requires each concrete table-row substitution to have
record or tuple shape. Forwarded and indirect calls retain the caller's
row evidence. This lets `df.schema` and `df.describe` inspect the live
schema through a generic wrapper, including on empty tables.

The VM owns stable whole-value sequence and table distinct, table
union, and attached keyed distinct. Admission checks structural equality
and the checked input/output relationship. Table union retains the live
left schema and the existing first-occurrence order even when named
fields were authored in different orders. Keyed distinct uses the same
ordered grouping cursor as HIR, suspends while the VM evaluates each
key, keeps the first original row, and publishes only after completion. Generic keyed callables retain lexical Hash evidence from their checked input type. The verifier rechecks Hash at authored references and direct calls.

Strict VM images also own first-class sequence distinct. A generic
reference requires lexical Eq evidence for its element type. Invocation
rechecks the closed sequence signature and equality capability before
using the existing stable distinct kernel. This covers eager startup,
ordinary invocation and use as a Map callback.

First-class table distinct and union likewise recheck the row type,
equality evidence, and result schema. A generic reference specializes
its schema from the checked callable instance before invocation. The
existing table kernels preserve the input schema for distinct and the
left schema for union, including empty results.

Table distinct and union also accept a row type supplied by lexical
Eq evidence instead of a fixed record or tuple. A reference over an
abstract row requires the same row type throughout its signature and
acquires its concrete schema from the checked invocation. This also
applies inside a closure that retains the caller's row evidence.

First-class `df.fill` and `df.present` share the optional-sequence type
check used for direct calls. Eager bindings can retain polymorphic
references, which specialize at each use. Tuple application, a retained
fill prefix, and Map callbacks use the original native kernels.

First-class `df.schema` and `df.describe` use the same signatures as
direct inspection. A stored generic inspector specializes to the input
row type at each call. `df.describe` retains its fixed result schema;
both operations read the input's live column order, including empty
named tables and positional rows.

First-class `df.cross` can retain a generic pair of table row types.
The verifier requires the result table to contain those rows in left,
right order. The VM specializes the positional result schema from the
checked instance for tuple or partial application. The shared kernel
keeps left-major product order and checks the output row limit before
materializing rows.

Named callables with checked residual-row evidence can use first-class
table inspection, cross product, cardinality, row extraction, reversal,
concatenation, and slicing. The verifier checks the exact type relation
for each operation. Direct application fits residual rows from the
checked operands, preserving nested column order in cross-product
schemas when either input is empty. The qualification fixture also
counts the positional product inside the generic callable.

Verified table assembly also owns column-record construction with
optional or structural cells, disjoint named extension, and collection
concatenation. The site verifies each column-to-field type and the
declared result schema. The existing kernels retain live schema order
and report extension-length or concatenation-schema failures in the
original operation. Reversal of checked sequences, strings, and tables
uses the same native kernel in both backends. Table reversal preserves
the live schema, including for empty tables.

First-class references to the table constructor, `df.extend`,
concatenation, and reversal use the same type checks as their direct
calls. Checked callable instances specialize named result layouts before
startup or runtime application. A shared VM-only fixture composes all
four operations through a polymorphic column constructor, a retained
extension prefix, and an empty table. Differential controls preserve
column-length and live-schema mismatch diagnostics.

Direct and first-class `df.extend` calls can extend a table with a
residual row. The verifier checks that the added columns are disjoint
from the existing fields and that the checked result preserves the
same residual row. A sibling formal or the checked result can establish
the full exclusion set. A returned closure can receive its own row or
retain a row from an enclosing call. A returned native reference
specializes when its checked arguments determine the row. The shared
kernel retains the source table's live field order and appends the new
fields in the checked order, including for typed empty tables.

A checked callback formal can supply the table for `df.extend`. Its
instantiated return signature supplies the residual row and checked
exclusions. The VM returns the callback's table through the ordinary
call path, then the extension checks the instantiated operand and
result types and uses the live layout. The same kernel appends fields
and checks height in eager initialization and entry execution. The
regression tests verify empty and populated tables under both optimizer
policies. Callback faults keep the callback's source span, and a column
height mismatch keeps the extension's span.
[Callback table fixture](../tests/fixtures/consummatio/callback-table-source.flx)

A record prefix operation whose open-row operand comes from a callback
still declines strict VM admission. The same checked program exercises
the fail-closed tests for eager startup and entry execution.
[Callback record merge fixture](../tests/fixtures/consummatio/unowned-callback-record-merge.flx)

A direct table-to-rows-to-table round trip with no attached result layout
evaluates the original table once and passes through the live table.
The VM verifier rederives that exact source expression and evaluation
order. A normal direct or first-class constructor over a witnessed
residual row sequence uses its checked result layout. Qualification
covers typed empty sequences, positional rows, differing live orders,
and an effectful source that runs once.

A returned closure can establish a fresh residual row through its own
checked formal while retaining an independent residual row from its
enclosing activation. The verifier ties each row to the formal that
supplies its exclusions and layout. Stored table constructors,
inspectors, collection operations, and deferred query constructors
specialize their checked arrow types at use. A function can also return
a table constructor whose fresh row comes from the constructor's later
argument. Qualification covers interleaved captures, ordinary field
types, eager bindings, partial applications, and typed empty layouts.

Strict execution can retain a checked argument for a native function
whose future row is still open. The verifier ties each partial
application to its authored reference. When a later call supplies the
row, the VM checks the full signature and layout against that
reference and the retained argument before invoking the kernel.

The table section reference `&sect` can retain its start and width in
separate applications or from one tuple while the table row is still
unresolved. A tuple finishes evaluating both operands before either
application. Section bounds are checked once the table arrives. A
strict action can also supply an inline forced table as a native
operand. The force destination verifies the same named fields and
types when the checked record order differs, and the value keeps its
live table layout.

Optional and Result operations can retain and retrieve a checked
payload with a residual row. Direct calls and stored references share
the carrier and payload checks. A table keeps its live layout across
construction, conversion, and retrieval, including at height zero.
Tuples and records can carry both a residual-row table and a table
whose row type is supplied by a checked formal.

An exact `df.extend` producer with literal empty columns can get a
column type from its caller. When the caller leaves a column type
unresolved, the VM preserves the producer's type in the empty table
layout. Schema, description, and count can read that checked table
through immutable bindings. The operation still checks the input
height and reports the original fault for an incompatible extension.
Empty column evidence also follows immutable aliases and exact named
producers of empty sequences or records of empty sequences. A caller
can supply the column type when it applies a returned extension
closure. Producer arguments finish evaluating before the kernel checks
the extension length.

A pending `query.filter` can retain a checked named predicate or
closure while the query row is unresolved. When the query arrives,
the VM checks the predicate against its concrete row. Materialization
owns predicate application and preserves the original demand order.
An exact factory can return a predicate with its captured values. A
partially applied predicate keeps its checked arguments when the
query is constructed, and the predicate runs at demand.

Exact empty-row constructors and `#:` with checked empty carriers can
produce named or positional tables with unresolved column types. The
VM verifies the original layout before returning the table. An exact
empty sequence from a named producer supports direct `#:` and an
explicitly typed `& #:` reference. The application uses the authored
contextual field order for both empty and live inputs. First-class
Schema, Describe, and Count can read the layout through immutable
aliases. A checked `query.from` over the empty table can be passed to
`query.run` through exact `query.limit` stages. Stored `&query.from` and
`&query.run` references follow the same source proof at application.
The query cursor charges for each authored stage and preserves the live
schema. Plan construction keeps the normal nesting limit and operand
fault order.

Exact named and positional row constructors and `#:` can also retain
an unresolved Optional payload type in a nonempty table. The verifier
follows the authored `?0` cells through literal producers and immutable
aliases. The VM checks the cells and layout before publishing the
table. Schema, Describe, and Count preserve its type names, column order,
row count, and missing-value statistics.

Cases and Match can supply a checked empty or absent-cell operand when
each arm establishes the same proof. The selected arm keeps its authored
work and fault order. Direct `print` renders a verified table using its
live schema and the ordinary output quotas.

An exact named factory can return a chain of unary closures that ends in
a checked empty-column extension. The VM verifies the returned callable
and its inherited row evidence at each application. A result-only column
keeps its symbolic type until the caller supplies a concrete instance.

Fallible success values, Match and Recover arms, and conditional joins
can transfer checked records and tables with equivalent named fields
in different orders. A nominal constructor can carry the same checked
payload into a typed failure. The VM keeps the selected value's live
layout across the transfer and evaluates only the authored path.

Strict VM also owns first-class nested-sequence and dense transpose,
dense section, shape, and ravel. Direct transpose and section in generic
dense functions use the same signature proof. The verifier checks that
views preserve the input element type and section bounds are natural
sequences. The shared qualification fixture composes eager generic
bindings, partial section application, and reads from strided and empty
views. Differential controls preserve jagged-sequence and invalid-bound
diagnostics.

## Callable and collection coverage — D-B02 and D-B03

The HIR and VM-only suites share the six source programs that reproduced
the reported ownership refusals. The strict VM checks run each program
under both optimizer policies.

- Exact division over scalar, sequence, and dense operands preserves
  each operand's checked Exact constraint and returns rational values.
  The dense case also runs as an eager initializer.
  [Generic division fixture](../tests/fixtures/consummatio/generic-exact-division.flx)
- Cartesian products of tables with nominal rows use the verified
  positional pair layout. The empty product retains both checked row
  types.
  [Nominal Cartesian fixture](../tests/fixtures/consummatio/nominal-table-cartesian.flx)
- A shape-guarded local tensor contraction uses the scoped callable's
  own dimension bindings, including when the local name shadows a
  global callable.
  [Scoped contraction fixture](../tests/fixtures/consummatio/shaped-local-contraction.flx)
- Stored dot and matrix-product references use their checked operand
  and result domains. Direct, tacit, and first-class tensor symbols
  share the same operations.
  [Tensor symbol fixture](../tests/fixtures/consummatio/tensor-symbol-call-forms.flx)
- The stream fold continuation owns direct calls, stored references,
  partial applications, and a tacit callable whose body folds a stream.
  [Stream fold fixture](../tests/fixtures/consummatio/stream-foldwith-call-forms.flx)
- An inferred stored Signa reversal carries its numeric evidence into
  later applications. The full fixture also checks the tacit and
  first-class forms of repetition, rank application, and outer product.
  [Signa fixture](../tests/fixtures/consummatio/signa-call-forms.flx)

## Constrained scalar arithmetic — D-B02

Strict composed actions own same-type scalar addition, subtraction,
multiplication, and absolute value under quantified Num and Exact
constraints. Powers require a checked natural exponent. Exact division
accepts independently constrained exact operands and returns a rational.
Image admission checks class membership at user references and call
sites. VM dispatch specializes symbolic results from the invocation's
type evidence. Differential tests cover all five numeric domains,
forwarding, references, partial application, work cutoffs, and forged
operand and class evidence. Other constrained scalar kernels and
combinations of capability constraints still need coverage.

Strict images also admit whole-value equality under Eq constraints and
scalar ordering under Ord constraints. Whole equality uses the existing
metered structural kernel, including for sequences and reordered record
fields. Constrained `=` and `/=` calls retain their original operators and
dispatch through the shared scalar comparison kernel. Admission requires
the same checked operand variable and its lexical Eq capability.
Ordering requires a checked specialization of the same operand type and
uses the existing scalar ordering kernel.

Generic minimum, maximum, and standard deviation use lexical Num evidence
for both direct calls and first-class references. They share the type
checks for sequence and dense reductions. Dense sum and product preserve
the element type, and dense extrema wrap each result in an optional.
Retained references specialize from a checked use before the native
kernel runs. Qualification covers eager calls, empty inputs, and all five
numeric domains.

## Rigid record-type equivalence — D-B12

Checked closed record types compare rigidly by label, without binding
variables. Raw Rust row-vector equality had incorrectly rejected reordered
generic return slots and Map types. The same error was independently found
and corrected in query row/callback guards and equijoin declared keys.
Actual field/schema identity and rendered order remain unchanged. Tests
cover direct, dynamic, bound, returned and mapped calls, query barriers,
work/fault/cancellation boundaries and forged source/evidence guards.

The join replay archive contains 2,688 work-cutoff observations against
historical HIR, pre-join same-revision HIR, new HIR and strict VM. The eight
unchanged fixtures have no unexplained differences. One reordered-key
fixture exposes the pre-existing HIR equality bug: the old engines fail,
whereas the corrected HIR and VM produce the declared result. Its raw
historical discrepancy is retained and explained, not silently counted as
historical agreement. See
`/tmp/consummatio-join-independent-replay/summary.json` and independent
`/tmp/qualification-join-oracle/archived_revalidation.json`.

## Retained storage and performance obligations — D-B03, D-B07

New generic Map, Sort, SeqBind and join continuations explicitly reserve
their retained signature backing once, lazily at their first real native
request. Completion before any callback request, including empty,
None/Err and projected-Sort completion, does not incur that lease. A real
request returning an immediate native value or partial still retains its
lease; cursor completion and abandonment release it. Six direct ledger tests
and 28 related work, cancellation, fault and ownership tests passed.
The historical NativeReturn envelope and safety caps remain unchanged.

Tracked physical storage is not an abstract logical-work charge.
The existing resource contract permits physical allocation cutoffs to
change with representation; it does not waive work, admission order,
failure precedence or wire-byte semantics. The join refactor preserves
all 738 sampled old-HIR/new-HIR physical cutoffs. The VM's tracked generic
continuation needs 4,224 additional bytes at the first-success cutoff in
the measured join fixture. This is an unresolved physical cost, not memory
or RSS parity, and remains subject to D-B07 and controlled qualification.

## Runtime refusal evidence — D-B13

The phase-2 executable can print an owned prefix and then refuse a bounded
`stream.iterate` collect while reporting `unsupported_entries: 0`.
That field previously counted static ingress declines only. Typed
unsupported stream/query plan classifications now emit a runtime event
before allocation, pull or owned/publication receipts. Semantic failures,
work exhaustion, cancellation and forged proof failures do not emit it.

Schema-2 audit records now include `static_unsupported_entries` and
`runtime_unsupported_entries`; their integer sum must equal the total.
Static declines still forbid image execution. Observation mode retains a
reliable runtime refusal after an owned prefix; strict qualification
rejects any decline. Missing or inconsistent breakdowns are unqualified.
Real CLI prefix regressions, synthetic exporter tests and Python negative
receipts cover this evidence boundary. Repairing the counters does not
implement the unsupported protocols or close their coverage blockers.

## Frozen phase-3 checkpoint and Preview regression — D-B14

The immutable release at `/tmp/consummatio-phase3-release` has executable
SHA-256 `ec4de83ccfdf4d4034e21ca9645c791047f497a620a2f783775c4f8c634b1931`.
Independent review verified the source archive, all 1,423 indexed files,
14 artifact hashes/sizes and 463 production build inputs. The sole
workspace divergence at that review was the disclosed later
`tests/tooling/compositio.rs` negative-fixture update. This remains a dirty
engineering snapshot rather than a clean integrated release candidate.

Workspace verification against those production inputs, with the disclosed
negative-fixture correction, passed 2,587 ordinary all-target tests and both
strict Clippy profiles. Audited suites passed 2,638 tests including the
corrected 230-test tooling replay and one compile-fail doctest; each
library configuration retains its pre-existing ignored test. Five no-HIR
tooling tests and the exact injected-reference-bridge test passed. Python
tooling/receipt suites passed 195 tests. The original stale-negative
failure remains in its raw log; the replacement tests a genuinely unowned
bounded Iterate plan, including runtime/static refusal accounting.

Frozen release replay passed all 288 generated three-arm observations and
owned 18 of 19 mandatory families under both optimizer policies.
Of 56 fixed-corpus rows, 38 passed full strict witnesses, 14 had exact raw
agreement but lacked mandatory positive witnesses, and four were reliable
ownership failures for finalization and reconciliation. The canonical
embedding client completed, but its full ingress witness contract failed
as described above. Numerical smoke matched 108 process outcomes; typed
relational smoke matched 136 CLI and 40 portable exchange outcomes.
None of these observations qualifies timing or physical RSS.

The required Preview calibration then failed four dependent-stream rows.
The same source succeeds in explicit HIR and in clean `b174e44` HIR/Preview
controls, but phase-2 and phase-3 Preview enter an old synchronous native
StreamCollect bridge during claimed VM startup. The existing
`vm_startup_active` boundary correctly refuses its recursive callback.
Broad representation eligibility therefore needs a separate, independently
reconstructed transitive execution-closure check before a startup claim.
Partial bodies may remain available to HIR-owned mixed Preview execution;
complete generic VM-owned demand must remain distinct. The remedy must
retain the guard, account conservatively for unresolved dynamic targets,
and add malformed-image and bounded semantic/fault/work regressions.

The original calibration and baseline controls remain at
`/tmp/consummatio-phase3-calibration.json` and
`/tmp/consummatio-phase3-stream-demand-regression`. New source changes
cannot be certified by the frozen phase-3 results. D-B14 and all other
release obligations remain open pending the integrated candidate.

The subsequent D-B14 fix independently reconstructs instruction call edges
and transitive legacy demand before granting startup, including conservative
unknown-call reachability. Ingress verification independently rederives
the eligible startup owner rather than trusting physical initializer
counts. Four focused tests pass exact output/errors, logical work, every
work/poll cutoff in bounded cases, malformed-source metadata and unchanged
strict refusal. A separate 48-observation replay matches clean baseline
HIR/Preview results and logical/wire counters. At that checkpoint the graph protocol still lacked VM ownership. Later
graph collection changes preserve the same reference guards.

The D-B08 evidence fix records actual outer public ingress once for each
evaluation, consumes provenance before delegated wrappers or host reentry
can reuse it, and masks independent nested observations. Actual capability
decisions and cancelled polls record their own events without additional
checks, polls or work. Seven focused tests pass canonical five-row identity,
frontend/admission/pre-cancel cleanup, sequential/reentrant isolation,
static-refusal API zeroes, real pre-Eval cancelled polls and resource/effect
equivalence. An unchanged canonical client passes the complete existing
strict embedding witness contract under both optimizer policies against
its matching development library. The updated release must repeat these
results; phase-3 artifacts do not certify either later fix.
