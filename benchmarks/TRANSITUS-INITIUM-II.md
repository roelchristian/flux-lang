# Initium II (0.101.04): aggregate startup ownership

The ordinary backend is still HIR. An explicit VM run must have independently
verified startup **and** entry ownership; a verified eager value cannot turn a
reference action root into a VM-owned program.

The existing scalar Full image retains priority. Otherwise an Island image
may contribute dedicated, zero-arity initializer owners. A cached Unitas
startup plan ties the complete ordered set to the admitted HIR's lexical
identity, root slots, source definitions and executable functions before
opening a runtime ledger. An incomplete Island set is not used even as an
ordinary HIR-to-VM island. Callable shells preserve their existing early/SCC
schedule. Only success publishes a prepared slot.

The admitted eager subset is closed literal, lexical read, sequence, record
and tuple construction, checked scalar operations, and two post-operand native
constructors: `form` with natural dimensions and matching primitive sequence
cells, and `#:` over matching closed primitive columns. Reuse Constructio
builders and the ordinary checked native kernels. Dynamic dimensions, cell
counts and column lengths are checked by the same kernels at execution, not
by inspecting values during admission. Range-producing `form` and rows/table
round-trip rewrites do not enter this cohort, nor do arbitrary native calls,
deferred stream/query demand, unresolved evidence, or unproved application.

An exact closure/reification or a suspended block can be constructed as
data. Its authored body, captures and value identity are preserved; acquiring
the value does not execute the body, force an action or confer ownership on
a later caller. The startup owner is not a callable transfer target. A fault
does not publish the unfinished value or retry the binding in HIR. Logical
work and cancellation use the existing staged checkpoints. The VM's register
and builder storage is tracked; physical memory usage need not be identical
to the reference evaluator.

The [Probatio V query witness](nucleus_ii/ready-in-query.flx) attributes
21 recursive entries to three eager bindings at its reviewed baseline:
5 for the table and 9 plus 7 for the two dense arrays. These are the startup
sites this change owns in Preview: both optimisation policies publish all
three eager bindings, consume 163 work units, and produce the original
stdout. The current schema-2 strict audit records 16 actual
`Eval::eval` entries and 16 HIR dispatches in the remaining mixed root;
startup itself refuses reference entry even in builds without the audit.
The reduced query similarly goes from 28 historical recursive entries
to 8 live ones with three verified eager publications and 150 work
units. The recorded baseline is not redefined by these live checks.
Explicit VM still refuses either root before running the verified startup.
Root construction and forcing remain separate qualification work.

Preview image and native-array counters include the new startup entries.
The shaped-call, nested query and numerical continuation witnesses now
account for those entries separately from owned callbacks or a packed
commit. For the staged opaque case, the startup image only constructs the
suspension; one reference root still forces the producer and no VM packed
commit or replay occurs. The opcode profiler's unowned control concatenates
two sequences at startup: no initializer is published through the VM,
no VM instruction is profiled, and eleven HIR fallback dispatches are
observed under each optimisation policy. Published historical opcode data
is not regenerated.

Reproduce the local focused checks with:

```sh
cargo test --locked --features backend-audit --lib initium
cargo test --locked --features backend-audit --test tooling electio
cargo test --locked --features backend-audit --test tooling probatio_reference
cargo build --locked --features backend-audit --bin flux
python3 -B benchmarks/probatio_v.py target/debug/flux --profile post-initium
python3 -B tools/transitus_census.py
```

## Strict startup follow-up: one exact integer matrix product

The [eager matrix fixture](initium_ii/eager-matmul.flx) keeps the three
eager declarations from the `structure` benchmark and deliberately has
no entry action. The focused embedding tests execute this fixture; the CLI
still requires an executable action. Explicit VM can publish the two literal rank-two
array forms and then one exact-integer product of their already-published
root slots. Admission checks the whole authored matrix-product expression,
the exact lexically resolved operand slots and their prior forms, and the
closed integer-array types. It does not evaluate literal values, check
dimension compatibility early, or grant authority to invoke a callable.
The verifier rederives the source certificate and checks the exact runtime
reads, operand registers and ordinary native return.

The ordinary matrix kernel still owns dimension errors, exact arithmetic,
work, cancellation, and allocation. A failed form or multiplication is
never published or retried. Preview continues to decline this startup
cohort and the default remains HIR. A verified composed root can use the
already supported named `arr.ravel` on the published product. The unchanged
`structure` benchmark still needs separate root support for `dim` and `,.`.

The focused `initium_eager_matmul` tests compare authored diagnostics and
logical budgets with HIR, observe the exact published cells without holding
runtime array storage, and reject same-typed slot substitution and an
attempt to replace the startup-only call with a generic native descriptor.

### Closed eager range, form and real conversion

An explicit VM startup may now acquire a separate verified recipe for
`:r (form SHAPE (.. LO HI))`, with exact integer range endpoints and a dense
real result. The operand graph can be written inline or split across earlier
published root slots; each read is independently checked for its authored
symbol, order, HIR identity, and concrete type. The certificate is bounded
in sites, reads, analysis visits, and expression depth. It carries no values,
does not infer dimensions, and does not permit forward reads, arbitrary
callbacks, computations for range endpoints, or other conversions.

The VM retains the authored Range, ArrayForm and ToReal boundaries. An
optimized, uncontrolled explicit VM run can hand off a nonempty compact
integer range directly to its one immediately following checked ArrayForm
consumer in the same startup initializer. It reuses the shared packed range
builder without creating a boxed sequence, calling the HIR evaluator or
restarting the producer. The Range reservation and Form shape check stay at
their original boundaries. The ordinary code remains independently verified;
split, empty, wide and controlled ranges keep it unchanged. Startup still
claims the entire schedule before executing any initializer, and the root
requires its own existing proof. HIR default and Preview are unchanged.

The `eager-range-cast.flx` and `eager-range-slots.flx` fixtures use an already
admitted `arr.ravel` root. The focused `closed_data` tests check source and
slot forgery, full-schedule refusal, rank zero and empty ranges, logical
work/failure parity under both policies, and strict publications without
reference entry. Audit rows distinguish authored `startup.numeric_calls`
from actual successful compact `startup.packed_range_forms`. This is not
comparison fusion or performance qualification. This covers one prerequisite
of the packed-expression, fused-comparison, and packed-contraction
benchmarks. Their downstream operations and terminal checks have separate
proofs described below.

### Closed eager real negation and ordered comparison

The same startup recipe may prove real dense `-:` and `<=` with two real
dense operands and a Boolean dense result. The verifier checks the exact
authored operation, lift, ordered operand windows, and prior publications.
The ordinary image keeps both operations in authored order, including
signed zero, shape errors, work and allocation checks. Preview and the
general admission rules remain unchanged.

The small [comparison fixture](initium_ii/eager-real-compare.flx) observes
negative zero, false and true comparisons, and normal publication order.
Its controls cover singleton expansion, rank zero, empty arrays, first
failure before publication, and work thresholds. The
[fused-comparison source](initium_ii/eager-fused-comparison.flx) is the
unchanged source generated by `nucleus.py`; the strict regression checks
ordinary VM ownership separately from the legacy Preview timing harness.
An optimized, uncontrolled explicit VM may activate the existing ready
numerical plan after a second proof: the whole initializer must be
`<= (-: a) a`, with two independently admitted authored reads of the same
earlier published real-array slot, and the exact verified ordinary operand,
result and return windows. The plan reads only the published value and
retains authored work and source-order guards. A miss or numerical replay
runs only the untouched comparison initializer, not the producer. Disabled
or controlled runs and comparisons of distinct arrays use ordinary
bytecode. Strict audits expose separate `startup.ready_compare_attempted`,
`startup.ready_compare_committed` and `startup.ready_compare_replayed`
counts. This is not general startup fusion or performance qualification.

### Closed eager real scale and offset

The bounded numeric startup recipe may also verify real dense multiplication
and addition with a literal real scalar on the right. It retains each
authored operand, left-array lift, intermediate result, and publication
boundary. The exact real dense `+/` terminal uses the ordinary ordered
last-axis kernel in the verified action body, including the original rank,
work and rounding behavior. A scalar or sequence sum does not use this lane.

The [small fixture](initium_ii/eager-real-arithmetic.flx) checks output and
work above and below the budget. The
[packed-expression source](initium_ii/eager-packed-expression.flx) is
byte-identical to the workload generated by `nucleus.py`. The strict
regression checks both explicit backends and optimization policies without
claiming fused startup execution or timing qualification.

### Eager real contraction through a named wrapper

The same startup certificate can select one authored call from an initializer
to an already installed monomorphic real `arr.mul` wrapper whose sole body
uses its exact two formals in order. The initializer must use one prior
published real array and its exact authored transpose. The wrapper remains a
normal VM call, not an inlined product: operand order, initial product
failure, shape checks, logical work, and publication all remain at their
original boundaries. The existing packed matrix specialization is selected
by the shared kernel, not by the startup proof. Neither arbitrary eager
calls nor freestanding eager transposes become admissible, and Preview is
unchanged.

The [small fixture](initium_ii/eager-real-matrix-wrapper.flx) checks the
product, independent admission and failing startup; the
[packed-contraction source](initium_ii/eager-packed-contraction.flx) is
byte-identical to the generated release workload. The regression checks
both explicit backends and optimizer policies, including actual packed
matrix completion only when optimization is enabled. This is not a timing
qualification.

### Eager literal named tables

The strict VM executes an independently checked `#[...]` initializer when
its authored source is a literal sequence of closed primitive records and the
checked named schema matches every row in field order. The certificate ties
each eligible constructor to its own verified initializer and root
publication slot. The same proof covers a typed empty table. Cell evaluation,
row order, physical table construction, work, and resource admission remain
with the ordinary checked operations; the new certificate authorizes no row
generators, computations within cells, open/nominal/positional layouts,
callbacks, or HIR fallback.

The `eager-literal-rows.flx` witness reuses the verified `:#` action reader.
This witness isolates literal-table construction. The next section covers
the keyed join; the subsequent sort and consumers still lack proofs, so the
full reconciliation fixture refuses before partial startup. Preview and the
production HIR default are unchanged.

### Keyed inner join over published literal tables

A verified eager initializer can now pair two earlier literal named tables
with the authored `*=[.id]` form (one same-name bare integer field; the two
source rows may have different layouts). This proof binds both exact root
loads, both native projection references, and the ordered positional pair
schema. It neither rewrites arbitrary key functions nor consumes a later
join, sort, or projection.

The VM uses the ordinary join kernel for stable right indexing, duplicate
pair order, output admission and final materialization. It keeps the
existing optimized column read and the generic row read; the latter
settles the same checked native projection application without transferring
to a recursive evaluator. The `eager-keyed-inner-join.flx` test verifies
ordered duplicate pairs under both policies. The canonical reconciliation
still declines before partial startup because its ordered result and later
consumers do not yet have proofs.
