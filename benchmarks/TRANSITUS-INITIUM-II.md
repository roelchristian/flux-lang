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

The VM retains the ordinary Range, ArrayForm and ToReal dispatch boundaries
and does not invoke the HIR form-range rewrite or a packed replay. As a
result, the optimized reference evaluator may use less tracked memory for
an inline form-range, where it can avoid retaining the strict sequence;
this is not memory or performance qualification. In either VM policy the
three normal kernels retain their exact work, operand order, and original
failure opportunities. Startup still claims the entire schedule before
executing any initializer, and the root requires its own existing proof.
The HIR default and the developer Preview are unchanged.

The `eager-range-cast.flx` and `eager-range-slots.flx` fixtures use an already
admitted `arr.ravel` root. The focused `closed_data` tests check source and
slot forgery, full-schedule refusal, rank zero and empty ranges, logical
work/failure parity under both policies, and strict publications without
reference entry. Audit rows report the new `startup.numeric_calls` witness.
This prepares only one shared prerequisite of the packed-expression,
fused-comparison, and packed-contraction benchmarks: their downstream eager
operations and terminal checks require separate qualification.

### Closed eager real negation and ordered comparison

The same startup recipe may prove real dense `-:` and `<=` with two real
dense operands and a Boolean dense result. The verifier checks the exact
authored operation, lift, ordered operand windows, and prior publications.
Neither operation is moved or fused into the other. The separate ordinary
kernels retain the packed single-operation and generic implementations,
including signed zero, shape errors, work and allocation checks. Preview
and the general admission rules remain unchanged.

The small [comparison fixture](initium_ii/eager-real-compare.flx) observes
negative zero, false and true comparisons, and normal publication order.
Its controls cover singleton expansion, rank zero, empty arrays, first
failure before publication, and work thresholds. The
[fused-comparison source](initium_ii/eager-fused-comparison.flx) is the
unchanged source generated by `nucleus.py`; the strict regression checks
ordinary VM ownership separately from the legacy Preview timing harness.
It does not claim a combined packed plan or performance qualification.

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
