# Flux implementation guide

The [language reference](specification.md) is normative. This guide maps
the Rust crate and records how to verify and measure changes.
The [design and development philosophy](philosophy.md) governs language design
and development.

## Compiler and runtime

Only independently admitted typed HIR executes, including in the REPL.
Layout inserts zero-width tokens anchored to authored bytes before import
discovery and arity scanning. After import resolution, the parser indexes
normalized delimiters and solves pending lexical call widths and bare aliases
iteratively, respecting sequential value shadowing. The formatter checks both
raw and translated streams when changing offside whitespace.
See the [tacit rules](specification.md#tacit-function-algebra) for arity,
scope and order.

Static operator morphology is shared in `core/morphology.rs`: the lexer
selects complete compounds before shorter prefixes, the parser reads
registered axis and key qualifiers, and the formatter preserves the same
attachments. The axis entries also supply the lowered call names for native
help. Policy-sensitive boundaries such as an open `@[` and historical reader
profiles remain explicit. Callable-dependent derivation and its lexical
arity evidence are resolved in the parser, not in this static catalogue.

Tacit bodies lower hygienically, and `!^ =>` lowers to checked action and
fallible nodes. Stable syntax IDs connect occurrences to types and operations;
reuse also checks declaration and pattern offsets. An iterative SCC pass
orders dependencies; recursive groups are monomorphic while checked and
generalized afterward under the value restriction, without reordering
initialization or effects.

The checker admits each expanded type against a 16,384-node limit and
depth 128 before copying substitutions or instantiating nominals. Tuple and
record builders admit members before copying; function builders admit the
whole arrow chain before construction. These are compiler limits per
expanded type, independent of runtime options and not a process-memory cap.

Nominal templates use lexical identity and simultaneous substitution of
ordered arguments. Runtime layouts use checked types, never sample rows;
monomorphic layouts keep their shared representation. Equality and hash
summaries either reject the class or give required parameter positions,
without recursively expanding constructor-local type variables. Inference
and HIR admission share the derivation.

For `rec` path constructors and restrictions, HIR requires an authored
named selector even at a matching function type. The runtime retains its
label path, copies updated records and shares unaffected data. A row
tail is a suffix; merging cannot append labels after an unresolved tail.

Dictionary literals carry ordered entries in AST and HIR; admission
checks key/value witnesses, hash evidence even when empty, and strict
bottom propagation. Evaluation uses a budgeted membership index and
grouping's canonical keys, checking each key before evaluating its value.

The [lazy stream](specification.md#lazy-sequences-and-bounded-batches-fluxus)
runtime keeps cursors private. Plans retain checked callbacks and backing
leases; each consumer gets independent limits and buffers. The cursor walks
upstream to downstream, draining partial batches in that order on take or
end-of-input. Terminal folds reclaim callback frames once accumulators
cannot retain them. Plan destruction is iterative, including captured plans.

## Source architecture

A single crate implements the checked interpreter, library and tooling.
Paths in this table are relative to `src/`.

| Directory | Ownership |
| --- | --- |
| `compiler/{syntax,resolve,types,infer,hir}` | Lexing, layout, parsing and source identity; lexical resolution, types and inference; typed lowering and admission |
| `compiler/modules.rs`, `compiler/driver.rs`, `compiler/driver/inspection.rs` | Source loading and compiler orchestration; checked inspection shares the driver's pipeline |
| `core/registry`, `core` | Built-in catalogue; shared primitive and lifting contracts and standard error constructors |
| `runtime/{engine,host,value}` | Checked execution, host capabilities, values, comparison and structural keys |
| `runtime/{array,numeric,table,relational}` | Dense and column storage, numerical kernels and plans, ordered table shortcuts |
| `stdlib` | Library domains; dispatch and host services remain in the runtime |
| `api` | Host-facing checks and execution for paths and in-memory source |
| `diagnostics`, `cli`, `tooling` | Source diagnostics, CLI and REPL, formatter, help and migration |

Public reexports (`check`, `eval`, `parser`, `semantic`, `builtins`) are
independent of the internal directory layout. Ordinary source, file-graph,
formatter, and REPL admission use the canonical grammar. Embeddings can
choose resource and execution options independently of source syntax.
Callers constructing low-level parser `ModuleMember` values directly should
set `unary_callback_slots` to the exported operand bitset (zero if none);
normal module loading supplies it from the declaration. The bitset affects
parsing only; the checked function type remains independently validated.
The old `*_with_syntax` embedding wrappers and `--canonical-syntax` CLI flag
are removed; use the ordinary entry points. Preparation always produces
independently admitted typed HIR on success, so `semantic::prepare*` no
longer accepts a compilation policy and `Prepared::hir()` returns a direct
borrow; its old `migration_reason()` accessor is removed. Externally
supplied HIR still requires independent validation. The
[migration workflow](migration.md) remains the boundary for older grammars.

## Machina execution

The [execution IR boundary](execution-ir.md) explains the admitted borrow
used for reference execution and reports implementation layer fan-out.

Use the [observation contract](observational-equivalence.md) when proposing
rewrites, specialization or differential verification.

Dense arrays share immutable buffers with shape, strides and offset.
Packed Boolean (one byte per value), compact integer and binary64
kernels walk row-major order and broadcast without copying expanded
inputs.
Transposition, permutation and sections reuse storage; contiguous
reshape can do the same. Wide exact values and decimals use generic
values. Compact exact overflow widens, and contractions retain
multiply-then-add and accumulation order.

Checked `form SHAPE (.. LO HI)` can fill a native signed or unsigned
64-bit buffer directly. Escaping sequences and wide ranges use ordinary
construction. Packed paths also cover selected bare callbacks and
seedless reductions; empty lanes and first-element semantics are
unchanged.

See [Numerical execution plans](#numerical-execution-plans) for when
checked real/Boolean chains avoid intermediate dense arrays.

### Explicit evidence and closed relations

Universalia checks optional method arities in nominal schema annotations
and lowers their values to the same checked callable fields as ordinary
records. A method reference does not name or search a registry of user
instances: regular name resolution and type checking validate the
chosen evidence. Nominal identities remain lexical, including imports.

The exact division relation quantifies independently over exact operand
domains when indicated by capability evidence. HIR admission rechecks
the selected result element domain, operand capability obligations and
collection lift. The evaluator still executes the ordinary rational
division primitive using its checked result type.

Unary constructor variables are a kind distinct from ordinary and row
variables. A complete type carries a saturated head occurrence and its
payload. A checked head binds an approved unary slot only. Result and
explicit Result actions hold their error type fixed; an owner-declared
nominal slot retains every other argument as part of lexical identity.
These arguments participate in occurs checks, generalization, matching
and evidence substitution. Runtime leases fixed argument data and
specialization entries, and never selects an instance from value tags.

A source contextual instance registers role-specific callables under a
lexical nominal owner. Inference checks callable signatures, and HIR
admission independently validates owner, prerequisites, arity, signature
and the pinned method. The compiler derives the required transitive
closure of root callables from checked targets; this includes the possible
targets of abstract evidence. It rejects reachable eager values, then
preinstalls only admitted callable shells without reordering initializers.
Concrete dispatch pins a source method; generic dispatch uses the checked
lexical constructor evidence and the immutable method table.

Fold and traversal source evidence is independent of the effect. A source
traversal authors its own decomposition and reconstruction, but needs the
separate `traversal` effect capability to use the ordered native kernel.
The registered tree delegates callbacks to that kernel, preserving
left-to-right order, failure cutoffs and replay. Neither the type contract
nor a passing law test is permission to reorder computation.

### Checked function modifiers

Modifiers lower through the same hygienic curried-function path as
composition. Rank and outer reuse dense kernels; iteration checks an
endomorphism and meters work and cancellation before each call.
Sequence window operators stage admitted slices before mapping, and the
window modifier targets the same operation. The dense qualified form
composes a window view with rank mapping.

Inference chooses the concrete contextual operation, lowering resolves
the alias, and HIR rejects unresolved aliases. The runtime does not
infer a context from values.

### Checked text rendering

The parser lowers template fields to internal direct calls and assembles their
text pieces with the checked string reduction. These operations are not
referenceable builtins. The checker evaluates a field in a pure typing context
and requires a concrete scalar after numeric defaults and overload resolution.
HIR admission rechecks the scalar/result boundary and requires constant,
bounded width and precision operands. Reusing the script scalar spelling does
not charge the host output budget or grant I/O privileges to a template.
Formatting accounts for text copies, padding and wide-number conversion before
allocating, and reuses immutable string storage when no adjustment is needed.

### Complex buffers and contractions

Homogeneous complex sequences may back a dense array with packed binary64
pairs. If the optional packing copy cannot be admitted, `form` retains
the shared cells instead. Both paths keep logical views and component bits,
including signed zeros. The checked complex matrix operations allocate
packed results directly when optimized, and ordinary values in reference
execution. They use the same ordered contraction and complex scalar
rounding as other checked operations; scalar lifting is unchanged.

On one Linux x86-64 Rust 1.85 debug build, running
`flux profile benchmarks/complexa_ii.flx` with `FLUX_OPTIMIZE=0` and `1`
gave identical output and 32,813 logical work units. Tracked peak changed
from 1,311,200 to 524,768 bytes; cumulative reservations changed from
1,311,632 to 525,200 bytes. This is an allocation fixture: a 128 × 128
empty-inner product followed by an adjoint. It is not a contraction
throughput or process RSS measurement.

## Runtime policy

Hosts pass `RuntimeOptions { resources, optimize }` with a
`ResourcePolicy` to `run_source_with_options`, `run_path_with_options`,
or a prepared program's `run_with_host_options` or
`view_with_host_options`. Use `FrameLimit::new(n)?.during(|| run())`
and `IoLimits::during` for the independent frame and byte caps.
Options validate per run; reentrant executions start with their own
defaults unless configured, and restore the caller's policy on exit.

| Environment variable | Default | Budget |
| --- | ---: | --- |
| `FLUX_MAX_RANK` | 16 | Maximum dense rank, 1–16; rank-zero values are supported |
| `FLUX_MAX_ELEMENTS` | 100,000 | Dense dimensions and volume, ranges and bounded table operations |
| `FLUX_MAX_MEMORY` | 268,435,456 | Bytes of admitted live payloads, frame storage, indices and instrumented scratch |
| `FLUX_MAX_WORK` | 1,000,000 | Shared logical work for evaluation, native algorithms and admitted optimized kernels |
| `FLUX_MAX_EXACT_BITS` | 1,048,576 | Exact numeric result size in bits |
| `FLUX_MAX_NUMERIC_ITERATIONS` | 100,000 | Instrumented numerical iteration ceiling |
| `FLUX_MAX_DEPTH` | 128 | Evaluation depth, 1–128 |
| `FLUX_MAX_FRAMES` | 100,000 | Simultaneously retained lexical frames, including the root |
| `FLUX_MAX_INPUT_BYTES` | Unset | Cumulative admitted input wire bytes |
| `FLUX_MAX_OUTPUT_BYTES` | Unset | Cumulative admitted output wire bytes |

CLI caps are decimal integers within the host representation. Byte caps
allow zero; unset retains individual format limits. Other caps are positive.
A host quota failure is fatal, including allocation failures during CSV or
JSON decoding; it is not a typed I/O result.

### Live memory, work and frames

Optimized execution is default (`FLUX_OPTIMIZE=1`). The checked generic
reference (`FLUX_OPTIMIZE=0`) keeps dense views and uses row-backed tables.
Typing, order and logical budgets agree; a tighter physical cap may admit
one layout but not another.

The ledger covers dense, table and aggregate backings, labels and text,
wide numeric limbs, exact ranges, and frame slots, bindings and type maps.
An allocation keeps its lease through aliases, views, packed columns and
derived rows; owned copies take separate leases. A sequence rest pattern
can share slot-only backing if at least half its capacity remains visible
and the hidden prefix has no heap payloads. Otherwise it copies, including in controlled
runs, without changing the logical charge.

Work estimates effort, not time: evaluation, native loops and committed
packed plans debit the same budget. Wide arithmetic adds deterministic
word-size and product costs and preflights scratch separately from results.
String and structural operations count UTF-8 byte blocks and visits;
stable sort estimates by length and key size after evaluating the keys.
Speculation declines dynamic string comparisons it cannot charge in place;
inline scalar costs are unchanged.

[Tail transitions](specification.md#tail-execution) still pay logical work.
Synchronous calls release newly created frames only if the checked result
cannot capture them. Functions and suspended blocks may use the root if
admitted HIR proves no local bindings or active type evidence are needed.
An independently admitted free-local plan also permits a small, immutable
snapshot of ready, frame-free scalar bindings when the enclosing activation
supplies no type evidence. This includes eligible anonymous callables,
reified named callables and suspended blocks; it does not move an early
callable shell or force a block. Captured storage is leased until the last
alias drops. A bounded check on a returned value can reclaim its defining
frames even when an owned capture escapes inside a structural value or typed
failure payload. Pending bindings, recursive references, dynamic evidence
and opaque value graphs retain the original links. Reference execution
(`FLUX_OPTIMIZE=0`) keeps linked environments. See the
[Captura retention workload](../benchmarks/memoria/README.md#captura-retention).
Potentially retained nominal or environment-bearing inputs still count
against depth. Sum constructors have a separate 256-level aggregate guard.
Opaque recursive native callbacks and actions have a host-entry-relative
bridge guard, not an OS stack probe; embedders must supply native stack space.

### I/O, cancellation and isolation

Use [Potestas host grants](potestas.md) to restrict suspended native
operations in a single run and [Custodia V scoped inputs](custodia-v.md)
to tie an embedder-owned cleanup callback to an acquired reader.

Wire counters cover script stdin, file reads, printing and file writes,
not source/module loading, REPL prompts or host reports. They count
admitted input even if decoding fails, not buffered lookahead or a rejected
EOF probe byte. Bytes already sent to a sink or staging are not refunded.
Known-size writes preflight the byte budget before touching the destination;
Arrow and Parquet stage privately and do not publish an over-budget file.

Print renders once into tracked staging before sending the line, charging
UTF-8 byte work and enforcing a separate 256-level nesting bound.
Interactive previews and diagnostics have separate presentation policies.

Hosts pass a `CancellationToken` to `run_with_host_cancellation`;
`CancellationToken::with_deadline(Instant)` sets a monotonic deadline.
Both stop at checked checkpoints on generic execution paths. Completed
effects remain, and a synchronous blocked host call cannot be interrupted.

Tracked bytes are not process RSS. Small owner/optional boxes, native
library and codec scratch (including some numeric digit formatting),
compiler/host allocations and allocator overhead may escape tracking.
Algorithm, source and format bounds still apply. Use process isolation
for untrusted scripts; runtime limits do not bound native memory, CPU or
filesystem capabilities by themselves.
For trusted batch runs, see [optional Linux process quotas](process-quotas.md)
for separate CPU, address-space, wall-clock and captured-output limits.

### Script resource profiling

`flux profile FILE [-- ARGS...]` runs once, preserving stdout and exit
status. On success, stderr reports work, tracked live/peak/cumulative bytes,
retained and peak frames, peak expression depth, and admitted I/O bytes.
Hosts can use `run_with_host_resource_metrics`. Classified memory categories
report cumulative reservations at those sites, not category peaks.
The report also includes size and alignment of selected Rust representations,
positive-byte reservation admissions and releases, lease ownership transfers,
and reference increments on tracked shared value buffers. These observations
are scoped to profiled execution and do not count general-purpose allocations
or all reference operations. See the [Memoria II baseline](../benchmarks/memoria/README.md)
for paired workloads and precise measurement boundaries.

`flux phases FILE` keeps its tab-separated timing protocol.
`FLUX_MACHINA_METRICS=1 flux phases FILE` adds DAG candidate, fused and
replayed counts, work, fused output cells and tracked peak/cumulative
reservations. It does not run the script a second time.
`FLUX_EXECUTION_METRICS=1 flux phases FILE` adds opt-in interpreter event
counts and can be combined with the numerical report in the same run.
See the [Machina VII baseline](../benchmarks/MACHINA_VII.md) for counter
boundaries and an output-free, reproducible workload suite.

### Executable IR inspection (Machina VII)

`FLUX_EXECUTABLE_IR=1 flux plan FILE` adds a developer-only admission
summary. It neither selects a backend nor executes any expression. Ordinary
planning, checking, interpretation, and the public typed-HIR admission
interface are unchanged. No executable image is serialized.

The independently admitted HIR is the input to a private register image
with typed slots, direct call descriptors, original literal spellings and
source provenance. At this stage the linked root declarations must all be
monomorphic primitive scalar code: literals and lexical reads, explicitly
vetted strict scalar kernels, saturated named calls and ordered guards.
The scalar graph may be recursive: lowering never traverses a callee from
its call site. An authored suspended entry can coexist with this cohort,
but stays opaque and reference-only (the summary's `entry` field says
`reference`). There is no pruning of mixed root declarations.
Shape/effect contracts, action-valued declarations, closures, higher
order/indirect calls, contextual evidence, aggregates, and graphs beyond
the private bounds decline without altering HIR admission.

A separate verifier consumes the image against admitted HIR. It checks
function ownership and startup order, call arity and operand order, closed
types, scalar lifting and evidence, table bounds and original source spans.
The checked instruction forms prove register initialization: each operand
comes from its verified child result and each branch writes the common
result before joining. No branch can target an unrelated region. The
explicit expression boundaries, resolve-before-operand instructions and
selected-arm tail transfers preserve the information needed for later
resource/depth charging, guard behavior, and cancellation. Numeric tokens
are not parsed or admitted against a runtime budget during this step.

### Indexed lexical frames (Memoria II Locus)

Independent typed-HIR admission assigns ordered slot layouts to the root,
callable formals, block declarations, pipeline inputs, and selected match
and recovery arms. Raw HIR cannot supply an address or carry an old plan
through readmission. Local reads in the current activation and root reads
at an authored HIR site go directly to an index. Captures and site-less
native probes use the admitted symbol table and lexical parent links:
these paths can still traverse frames, but no lexical frame owns a hash
table. This does not change the VM's private register instruction format.

Value backing is charged lazily at the original binding preparation or
insertion sites; allocating space does not mark a binding ready. A
proven scalar tail transfer may carry the exact same-layout slot backing
into its replacement activation after clearing all former values. This
reuse does not retain captures or bypass structural evidence allocations.
The original frame cap, expression/work charges, evaluation and
initializer order are unchanged. Measured bytes describe the new physical
layout, not an unchanged allocation model or process heap footprint.

`FLUX_EXECUTION_METRICS=1 flux phases FILE` reports direct
`lexical_slot_reads`, fallback `lexical_symbol_lookups`, parent-path
`lexical_frame_probes`, and `reused_lexical_slot_buffers`. A frame probe
is now a check on the fallback path, not a per-binding hash probe. See the
[matched Locus measurements](../benchmarks/LOCUS.md).

### Registrum scalar execution (experimental)

The reference HIR interpreter remains the production default. A leading
`--backend default|hir|vm` applies to script execution, `run-hir`, `profile`,
`phases`, and the REPL; `FLUX_BACKEND` supplies the same choice when no flag
is present. `run-hir` remains the checked-input execution alias: use
`flux --backend hir run-hir FILE` to explicitly select the reference runtime.

| Selection | Execution contract |
| --- | --- |
| `default` | Current production backend (HIR). |
| `hir` | Reference execution only, with no VM delegation. |
| `vm` | Independently verified VM execution and shared native kernels. Unsupported startup or root admission is diagnosed before any authored effects; later unsupported execution fails without a reference restart. |
| Preview | Developer-only `FLUX_REGISTRUM=1` when neither explicit selector is set; verified VM regions can run inside otherwise reference execution. |

Strict `vm` is not yet a promise that every valid Flux program is executable.
It never treats a compiled island as proof of whole-program ownership, never
falls back to the recursive evaluator, and does not require an audit build to
enforce this constraint. Optional backend audits still report actual
execution. No work already performed is replayed after selection.

Rust embeddings can use `ExecutionBackend::Hir.during(|| prepared.run())` or
`ExecutionBackend::Vm.during(|| …)` for explicit selection without changing
the shape of `RuntimeOptions`. The scope applies to the current thread and
restores the previous choice on return or unwind; nested calls do not change
an execution that has already started. Explicit scopes, including `Default`,
also take precedence over the old developer toggle. With strict VM selection,
invalid host options and an already cancelled token are reported, in that
order, before VM ownership admission. This check performs no authored work
and leaves the existing runtime cancellation checkpoints in place.

Radix distinguishes no entry, independently verified suspended roots,
supported raw non-action entries, and reference roots before runtime work.
A verified suspended root enters the ordinary action block protocol once;
nested forces, fallible propagation, host-leaf checks and native traversal
keep their established owners. Guarded read and print leaves no longer
need a separate contextual operation to qualify: each forced value still
needs an exact, checked producer. The existing developer Preview retains
its earlier root selection for reproducible mixed-execution measurements;
explicit VM selects the new roots using the same verifier and machine.
The host settles a single completed
value with the shared script status or inspection presentation rules.
In particular, inspecting a suspended value does not force that value.
Unowned startup and roots still decline strict VM execution rather than
falling back. A guarded root does not widen dynamic force admission by
itself: neither an unrelated known leaf nor Optional absence can prove an
opaque action producer. Cross-region startup and general dynamic action
owners remain separate work.


Registrum shares checked lexical frames, application admission, scalar
kernels and literal guards with HIR. Its tracked temporary register windows
and continuation stack do not allocate a native Rust frame per scalar call:
non-tail calls save explicit continuations and tail transfers replace the
active window. Expression scopes still observe the same configured depth,
numeric limits, fuel and cooperative cancellation checkpoints. Scratch
register/continuation leases raise tracked peak memory in some workloads; the
prototype does not claim lower RSS or superior throughput. A failed lease
after execution begins is fatal, not a reason to attempt the expression twice.

Vocatio III adds verified contiguous operand windows, first-order callable
references, partial application, and ordinary indirect `@` to this cohort.
A callable can come from an admitted root declaration, an initialized
callable-valued root binding, a case arm, or a checked partial application.
The verifier checks reference ownership, exact closed signatures, and
the full ordered source expressions in each register window. Named direct
calls still resolve the callable before evaluating operands. Indirect
calls evaluate the callable expression first and use the same checked
application ABI as the reference. A partial constructs its retained prefix
without invoking the body. The register path for a saturated root call of
more than two primitive arguments transfers operands straight into its
checked lexical slots, without a transient argument or type vector.

Captura adds verified scalar body islands for anonymous closures, local
named callables, and scoped recursive groups. The reference evaluator
still creates and owns the callable and performs ordinary application
admission. The VM uses the same environment: an eligible owned capture
is read by a checked slot and lexical identity, while linked captures
retain the existing readiness and lifetime rules. Declined factories do
not prevent admitted closures they create from using the VM. The original
closed-root cohort retains the contiguous register fast path.

For a scalar signature with compact type evidence, the same body image can
be used for distinct primitive instances. The body entry verifies the
existing declaration-local witness before charging any of that body's work.
In those partial body islands, a nonprimitive or unproved instance uses HIR
from the start of the body.
No instance cache, alternate capture store, or runtime type discovery is
introduced. The island cohort does not execute closure construction,
arbitrary indirect calls, contextual evidence, shape-bearing signatures or
effects. Those operations and pending result checks still use the reference
contracts. A prebound prefix retains its existing tracked allocation policy.
See the [Vocatio counter fixture](../benchmarks/VOCATIO.md).

Images with independently verified complete callable coverage additionally
verify ordinary source-quantified type variables throughout closed aggregate,
callable and action signatures. The shared structural evidence fitter supplies each
lexical instance; repeated template variables must agree across inputs and
result. Before entering a body, the VM preserves the caller's resolved
destination type and compares it with the callee's result resolved in its
new frame. Returning a closure or suspension retains its original capture
and evidence lifetime. This does not admit open rows, arbitrary constructor
heads, nominal or contextual callback bridges, or an otherwise unsupported
operation. Existing constructor-witness and source-call preflight checks
remain separate requirements.

Closed aggregate value slots share the compiler's owned-type admission budget
of 16,384 nodes and depth 128. The VM adds no field-count or field-label
restriction. A projection's compact offset is optional: wide rows use the
authored name through the shared checked accessor, preserving materialized
field order. Tuple construction records its exact checked count in `u16`
and retains canonical allocation and publication. Open rows, constructor
evidence and native kernel contracts retain their separate admission rules.
Callable arity uses its checked `u16` representation and the same whole-type
budget; compact evidence and small-call optimizations retain their own
eligibility without restricting the ordinary call path.

An authored body may also retain ordinary type evidence absent from its
signature. A separately verified list names each inherited variable and its
exact enclosing source binder. Closure creation keeps the existing linked
environment whenever type evidence is present; suspended blocks inherit the
same scope on force. Before entering a body, the VM finds each witness only
along that retained parent chain and compares it with the prepared frame's
instance. A variable also appearing in the callable signature remains tied
to its captured binder, so a changed callable instance cannot shadow it.
Own signature variables and inherited evidence have separate metadata;
closed callback preparation and constructor/context exclusions keep their
existing meaning.

Constructor-polymorphic Map has a separate source-scoped Functor proof.
Own and inherited constructor grants name the exact checked binder and
capability; symbolic register types alone confer no method authority.
Signature matching shares one payload substitution and one constructor
substitution across all operands and result, including Result's fixed error
type. At runtime, checked lexical `FrameEvidence` selects native Sequence,
Optional or Result Map. Captured witnesses must agree with the prepared
frame, including when a head appears in a returned callable signature.
Optional/Result use the shared zero-or-one payload protocol and preserve
the original failure identity and span. Callbacks resume through the same
VM return stack. `vm_contextual_map_selections` records actual successful
lexical method selections. The existing Applicative injection proof stays
separate; Action and authored nominal head methods remain unqualified.

Capture counters distinguish `vm_owned_capture_reads` and
`vm_linked_capture_reads`. `vm_compact_body_entries` and
`vm_evidence_declines` distinguish admitted primitive body executions from
whole-body fallback. They report behavior of the selected prototype, not
overhead savings or memory measurements.

Nucleus shares the native call seam between the interpreter and selected VM
body islands. Closed arrays, primitive-element sequences and streams, and
tables and deferred queries over small closed record schemas occupy
whole-value register slots. Verified sites currently support dense dot
and matrix products, query limit and materialisation, and bounded stream
construction and collection. Native kernels preserve checked arguments,
dynamic guards, work, and callback order; a query limit cannot mask an
upstream failing stage, and a stream limit does not demand an excluded
suffix. Materialisation uses the existing guarded callback route, not a new
universal resumable kernel. A returned deferred object still follows the
reference lifetime rule even when its element type is primitive. Numerical
DAG and projected-sort plans keep their pre-operand reference schedules, and
cheap shape-only consumers retain their existing HIR path.
The [Nucleus gate](../benchmarks/NUCLEUS.md) distinguishes actual VM dispatch,
successful packed contraction, and preserved numerical fusion.

With `FLUX_EXECUTION_METRICS=1 flux phases FILE`, the
`scalar_vm_instructions` row is zero in reference or declined runs and counts
actual instruction dispatches in the experiment. This is not a work-unit
counter. Reference HIR dispatch counts naturally fall when Registrum handles
scalar operations; the measured logical resource contract remains shared.
The experimental image is built once at host entry and verified before
execution; its construction is included in this prototype's `eval_ns`.

## Callable descriptors

Independent HIR admission derives one immutable descriptor for each named
function and anonymous callable, keyed by its uniquely owned body. The
descriptor holds formal symbols, the checked signature, open-row admission
metadata, and any shape contract. A raw HIR recheck discards old descriptors;
there is no global cache or new public HIR format.

Closure construction and cloning share the descriptor; lexical environments,
applied type instances, and partial-argument leases remain per runtime value.
A pending shape return shares the same descriptor and keeps only its own
observed dimensions and frame bindings. Thus no closure construction or user
callable copy duplicates a checked signature, formal list, or shape contract.
Preparation carries one metadata copy per callable even if that callable is
never constructed. Runtime instance matching, builtin reference metadata,
and lexical frame reclamation are unchanged.


Continuatio admits two additional opt-in execution paths. It binds an
executable scalar arm to its exact HIR pattern or typed recovery edge: the reference
matcher still evaluates the scrutinee once, probes arms in source order, and
materialises bindings only for the selected arm. A strict, closed scalar
sequence fold takes a checked native continuation whose two logical
applications share one per-element frame scope. Actual scalar callback
returns can resume the same VM, with the reference evaluator still handling
unsupported bodies, compound accumulators, stream/dense/contextual folds,
lexical failure dispatch, effect suspension/force, and finalization. No path retries
an already started callback. See the [Continuatio verification
matrix](../benchmarks/CONTINUATIO.md).

### Compact execution evidence (Testimonium, 0.92.03)

Admission also classifies each callable's signature. At saturated closed
user calls, neither the inputs nor the return can contribute lexical type
substitutions, so execution skips the instance fitter. A direct saturated
closed call reuses its checked signature instead of constructing a
specialized callable. This does not skip shape, work, or frame admission.

For up to four arguments and a result with admitted primitive/value
variables or simple constructor applications, a declaration-local
`EvidenceId` packs primitive type IDs and supported constructor heads.
The same layout and checked witness inputs yield the same encoded ID;
saturated repetitions with that evidence do not allocate type trees,
hash entries, or cache keys. Initially the compact heads are Optional,
Sequence and Action; the runtime never derives them from values or host
authority. Actual composite types in a binder, fixed-error heads, nominal
identities, ordered rows, and other rich signatures use the existing
tracked structural fitter. This is neither a global type interner nor
new runtime instance search. Each frame owns only its needed admitted
metadata; inherited scope order and the existing first witness win.

The opt-in `FLUX_EXECUTION_METRICS=1 flux phases FILE` counters distinguish
saturated closed calls that skip fitting (`closed_instance_calls`),
structural fitter entries (`structural_instance_calls`), and compact or
structural evidence frames. The pre-existing `instance_frames` is their
total, not a heap allocation count. Runtime shape obligations, lexical
constructor order, and host enforcement happen at their existing boundaries.

### Checked invocation storage

The application protocol accepts an owned buffer or inline storage for zero,
one, or two argument values and their checked input types. Direct named
calls and native callbacks use the same path. Primitive dispatch still
receives owned arguments when needed, and an escaping partial application
retains an immutable, charged prefix. The ABI neither changes lexical arity
nor precomputes any operand.

A monomorphic binary user call can skip the intermediate partial when the
admitted descriptor, checked operand/result types and any specialization
agree on primitive types, with no bound prefix or shape contract. Both
application checkpoints still occur in order, before and after the second
cell is obtained when a native operation supplies it. A callable that runs
its first stage to compute its second stage keeps ordinary curried dispatch.
Logical work and cancellation charges do not depend on whether the transient
prefix needed heap storage. Ordinary native dispatch and outer ScalarLift
scheduling stay separate from inline packet marshalling. Saturated scalar
callback preparation returns to a thin continuation before reentering the
evaluator. These boundaries preserve native stack headroom without changing
the bridge safety limit.

## Array shape refinements

Forma's opt-in shape pass runs after canonical element-type inference. It keys
statements, parameters and direct calls by lexical symbol identity; a
signature's dimension slots are distinct from both type variables and slots of
other lexical declarations. The pass checks result assertions and propagates
facts through a bounded, conservative set of shape-preserving and
shape-transforming operations. Unsupported operations leave dimensions dynamic.
Programs without shape annotations or `arr.get` skip the pass. A direct
`arr.get` requires a known coordinate vector and exact in-bounds dimensions
from this pass, even when the source contains no shape annotation. Its scalar
element signature is checked independently by HIR admission; the source bounds
proof is not represented as a new HIR witness, and defensive runtime checks
remain in place. Raw builtin reification is rejected at both boundaries;
fixed-shape named wrappers retain the usual callable guards.

Lowering records annotated input dimensions in HIR apart from rank-independent
element schemes. HIR admission checks the guard against each actual callable
domain and arity. A user callable carries its guard through references and
partial application; each saturated invocation validates all shapes in authored
argument order before allocating its lexical frame. This checks metadata
only, meters work at the argument boundary, does not materialize views, and
does not change numerical reduction order or relax existing runtime checks.
Result facts are source checking evidence, not licenses to elide runtime
array checks or infer types from runtime values.

## Numerical execution plans

The numerical planner shares checked instructions and a packed output backend
across two admission schedules. The ready schedule re-derives a fixed-size
graph from checked HIR without evaluating its operands. It reads ready
immutable packed inputs and scalar literals. An admitted region includes a dense binary operation
with two array operands, a checked callback map, or an ordered final-axis
reduction, not just a chain of unary or array-scalar operations. It supports
compatible broadcasting, strided views in logical order, and checked compact
integer-to-real conversions. Final-axis sum, all and any consume fused cells
in the original order.

The staged single-input schedule handles at least two shape-preserving direct
real or Boolean stages when ready speculation declines. Its length is bounded
by the remaining expression depth, not the ready schedule's 32 graph slots. It
admits real negation, absolute value, sine, cosine, arctangent, hyperbolic
tangent and identity `:r`; Boolean complement, conjunction and disjunction
with right literals; and finite real right literals proven total (add/subtract
signed zero, multiply by magnitude at most one, divide by magnitude at least
one). It evaluates its checked input once, including any effects already
explicit in that input. With enough headroom it fuses the stages while charging
their original logical work. Otherwise it evaluates the original stages over
that same input. Static `flux plan` reports staged prefixes separately from
ready candidates without running the input; the numerical-plan candidate,
fusion and replay counters still report ready speculation only.

Machina IV can include dense `@:` and `arr.map` stages when the callback
is a direct builtin reference or a ready, unbound alias with a proven
same-domain real or Boolean signature. Its scalar operation must be total,
pure and call no other callbacks. Callable operands retain their own work
and checked provenance. Map–map and map–last-axis-reduction avoid
intermediate arrays without reordering arithmetic or performing any
callback speculatively. A lone already-packed real map before an ordered
reduction keeps the materializing path for strided inputs: the measured
extra cost of tiled gathers outweighed saving its temporary array.

The standalone dense map also specializes an unbound user function whose
admitted body consists only of the formal input and up to eight checked
total scalar unary operations. This includes same-domain rank-one
callbacks instantiated to a real or Boolean item; the first cell still
executes the ordinary callback to admit the actual frame, substitutions,
depth and memory. Bulk metering applies only if its observed charge
agrees with the static instruction count and covers all later cells.
Captured value loads, opaque calls and arbitrary closures keep their
existing evaluator; no capture relocation, SIMD or parallel execution
is performed.

DAG admission checks source order, depth, volume, logical work and live-buffer
headroom before evaluating cells. A failed tentative cell abandons the packed
output and replays checked execution once, suppressing ready speculation
but still admitting eligible single-input regions. This preserves the original failing stage
and span. Exact wide, unsupported callbacks, unsafe shapes and other unproven
regions use existing execution paths. Packed matrix multiplication uses
independent output-column panels only after an overflow proof; it never
reassociates a dot product.

Machina V specializes checked unbound `#` and natural/integer `+/`
references over already admitted sequence windows, prefixes, suffixes
and blocks. It preserves slice-copy and callback checkpoints; sum still
reduces each slice left to right. Low exact-bit limits, insufficient
native-leaf depth headroom or other callbacks use ordinary mapping.
The shortcut does not fuse across slices or bypass memory admission.

Pair `benchmarks/machina.py` with `benchmarks/machina_iii_oracle.py`;
report materialization reductions and regressions, not just faster workloads.
The `functional` group measures composed maps, ordered reductions with
contiguous and strided inputs, polymorphic scalar callbacks, and a partial
control deliberately kept on the non-fused map path.

### Diagonal geometry

`arr.diag`, `lin.diag`, `lin.eye` and `lin.trace` share the same
logical diagonal positions. The public boundaries remain distinct:
`arr.diag` returns a rank-two input's strided view and rejects other
ranks with a diagnostic; the extracting arm of `lin.diag` retains only
an owned diagonal and returns typed shape failures. In the constructing
arm of `lin.diag`, a packed natural, integer or real vector can populate
a packed matrix directly. Generic, wide and decimal values keep the
representation-preserving path. Work is charged at the original
boundary; physical memory admission can differ for the narrower buffer.
`lin.trace` checks that its matrix is square, then adds the logical
diagonal cells in order without building a diagonal array.

See [diagonal extraction and reconstruction in Flux](../examples/mathematics/diagonal-geometry.flx).
For an allocation comparison, use matched builds and run
`FLUX_OPTIMIZE=1 flux profile benchmarks/diagonalis.flx` on both.
Check the output and `work_units` before comparing `tracked_peak_bytes`
and `tracked_cumulative_bytes`; repeat with `FLUX_OPTIMIZE=0` for the
generic policy. These are tracked allocations, not process RSS.

In matching Rust 1.85 Linux debug builds, the 128 × 128 real fixture
retained the same result and 16,801 work units as the pre-Diagonalis
baseline (`ed3623c6`). With optimization enabled, tracked peak fell
from 656,664 to 132,376 bytes; cumulative reservations fell from 657,976
to 133,688 bytes. The 524,288-byte difference is the replacement of
16,384 generic value slots with packed reals on this build. The
unoptimized profile was unchanged. These are allocation observations,
not a speed claim.

### Ordered comprehension stages

Sequence comprehensions use checked sequence map, filter and bind. They
do not opt into dense numeric kernels merely because their callbacks are
numeric. A rewrite must preserve source and callback-construction order,
the materialization boundary between stages, and the admission points for
work and memory. In particular, moving a projection across a full filter
stage can change the first diagnostic even if every successful output
would be the same. The comprehension differential tests pin these
boundaries in both execution modes before any future specialization.

## Tables and queries

Schema and logical row order are independent of storage. Eligible columns
use shared typed buffers, with a validity bitmap for supported nullable
payloads. Wide values, decimals and nested optionals retain their tags;
incompatible layout or per-row field order uses rows. Ranges and reversals
can share columns. Mask selection and noncontiguous groups gather ordered
indices; bare projection keys can group without building rows first.

A checked `df.select` body that constructs a closed named row solely
from direct projections of its parameter can share column payloads
when selecting, renaming, reordering or repeating fields. Ordinary
`.field t` still returns a sequence; projections and row extraction
can materialize values. General callbacks and join ordering are unchanged.

Eligible typed CSV reads build columns directly after
[grid validation](specification.md#csv). Eager fallback reuses the
validated text without reopening the file.

Query nodes retain checked row types, ordered layouts and stage spans.
Materialization follows dependency order and reuses eager semantic
fallbacks. Column predicates may be lowered from a restricted total HIR
subset; field-only projection/filter fusion requires proof of slots,
logical work and depth. No rewrite crosses arbitrary callbacks, partial
arithmetic, joins or external I/O. Native grouped summaries share
Statistica's checked operations and use host limits, not a fixed row cap.
See the [reference](specification.md#deferred-queries-and-table-analytics)
for logical inspection and analytics operations.

Arrow and Parquet bound the wire envelope before decoder admission and
build columns when possible, otherwise rows without reopening. Export
atomically publishes the completed staging file without clobbering.
The [IPC stream fold](specification.md#arrow-ipc-and-parquet) admits
one checked wire frame at a time. A successful callback releases newly
created lexical frames if its accumulator cannot keep them.

See `benchmarks/tabula_ii_oracle.py` for ordered semantics and failure parity
and `benchmarks/tabula.py --native` for million-row workloads.

## Verification

From the root, with Rust 1.85 or later:

```sh
cargo fmt --all -- --check
cargo test --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release
```

Integration targets are `compiler`, `language`, `data`, `tooling` and
`examples` (`cargo test --locked --test NAME`). Add tests as modules under
the owning target rather than standalone files at the root of `tests`, so
Cargo does not link another integration binary. The
[example harness](../examples/README.md#inputs-and-verification) exercises
ordinary and strict HIR with both policies in isolated directories.
Use canonical source for ordinary compiler, tooling, and runtime fixtures.
Keep older spellings only in migration fixtures, explicit rejection tests,
or when replaying a pinned older release.

To change the advertised language draft, edit
[`language-release.txt`](../language-release.txt), the opening draft label
in the README and language reference, and the latest numbered changelog
heading. Update the top range in the changelog index, or add a new range pointing
at the newest numbered heading. Keep the older anchors. The tooling tests
compare those labels against the manifest and the actual CLI banner. The Cargo package version tracks the Rust
implementation independently.

For before/after checks, build a locked release from the
[pre-cleanup typed baseline](https://github.com/roelchristian/flux-lang/tree/cbb2e915087f7d6437d7e5e9d572430d640426dc)
as `BEFORE` for workloads it can admit canonically. For pre-Ordo performance
replay, use the benchmark scripts and compatible binaries from the pinned
[pre-Canonica checkout](https://github.com/roelchristian/flux-lang/tree/00d2805582265ca939cc2fbb2d2a22e77d0b4778).
The pre-cleanup tree preserves the retired test-only `legacy-oracle`
feature, its API and the historical measurement replay instructions.

```sh
python3 -B benchmarks/differential.py BEFORE target/release/flux --typed-oracle
python3 -B benchmarks/numerical_equivalence.py BEFORE target/release/flux
python3 -B benchmarks/algebra_oracle.py target/release/flux --rounds 48
python3 -B benchmarks/tabula_ii_oracle.py target/release/flux --cases 2 --exchange
```

CI runs numerical equivalence, [Algebra](specification.md#linear-algebra-and-complex-numbers-algebra)
and Tabula II smoke checks on Linux. The numerical gate compares status,
stdout and first diagnostic and span in both typed modes; `--cases 0` uses
only fixed cases. The [exact oracle](../benchmarks/exact_numeric_oracle.py)
covers integers, rationals and decimals. Algebra verifies exact systems and
real-factorization reconstruction, orthogonality and residuals. Tabula II
optionally uses `--pyarrow` for independent interchange; Python alone suffices
otherwise. These are correctness gates, not performance measurements.

### Statistica verification

Momenta gives `stat.describe` one stable ratio-key workspace for its
five ordered fields. Finite binary64 moments accumulate integer multiples of
`2^-1074` (and squared units); bounded chunks merge by adding their
counts, sums and squares. The final mean and centered population variance
are exact ratios before existing binary64 emission. For exact input types,
the operation uses guarded centered passes rather than mergeable raw sums,
which could exceed the exact-number limit on otherwise admissible data.
Standalone and sliding statistics retain their own established kernels.
See the [paired and grouped fixtures](../benchmarks/momenta/README.md).

Regression shares the checked QR implementation; inference reuses
distribution kernels. See the
[statistical contracts](specification.md#statistics-probability-and-inference-statistica)
for numeric domains, accumulation and pure generator states.

```sh
python3 -B benchmarks/statistica_oracle.py target/release/flux --rounds 16
```

The oracle checks prelude statistics, exact and approximate summaries,
probability tails and regression in both typed modes.

## Interactive inspection

The REPL keeps a bounded, session-local cache of canonical lexing and layout
results. Cache entries are keyed by exact source text and store fragment-relative
tokens, so repeated submissions and unchanged dependencies avoid re-lexing and
layout while diagnostics still use the current graph's offsets. Dependencies
are still resolved and read afresh; namespaces, callable arities, parsing, type
checking, and independent HIR admission are not reused by this cache. It retains
no executed values or initializers and is cleared on session reset.

The REPL accepts a declaration-only candidate only after ordinary loading
and checking. Reuse checked metadata only for matching source and dependency
identities; never retain frames across HIR generations. Terminal editing
and completion are separate from piped input. Previews read logical cells
and columns; `:time` separates evaluation from rendering and can report
work and peak tracked bytes. See the [REPL reference](specification.md#native-environment)
for commands and [Instrumenta](../benchmarks/instrumenta.py) for transcript
checks that include load, static queries and output.

## Performance

Use locked release binaries from the repository root. Match compiler,
platform, inputs, policy, limits and repeats across arms; record each
revision. The [paired runner](../benchmarks/paired.py) verifies output,
clears inherited `FLUX_*` overrides, excludes warmups and reports binary
SHA-256, settings, wall time and Linux peak RSS when available.

Wall time includes startup, checking, setup and output, not Python fixture
generation or validation. Phase metrics split parse (including module
loading) and evaluation (including setup and output); neither is kernel-only.
A cutoff is not a timing.

| Suite | What it measures or checks |
| --- | --- |
| `phases.py --local-dependencies` / `--tacit-layout` | Read the parse phase for dependency chains, offside declarations and nested prefix trees. |
| `phases.py --monas --metrics` | Ordered collection, traversal saturation and the empty-branch cutoff. The two operations need not allocate or charge the same work. |
| `phases.py --p2 --metrics` | Named/tacit inference, forward arity, contextual evidence, action-chain construction versus replay. Compare work only within a workload. |
| `phases.py --context-contracts --metrics` | Direct and generic nominal map and generic Optional. The paired check enforces work parity per fixture. |
| `machina.py` / `tabula.py` | Paired numerical and tabular workloads; use the generic switches to compare execution policies. |

Use `BEFORE` from the [verification baseline](#verification) or a locked
release that supports the same workload. Optional phase measurements and
`--reference` checks are documented by the scripts' `--help`.

```sh
python3 -B benchmarks/phases.py target/release/flux --local-dependencies --runs 3
python3 -B benchmarks/phases.py target/release/flux --context-contracts --metrics --runs 7 --baseline BEFORE
python3 -B benchmarks/machina.py BEFORE target/release/flux --compare-generic --phases \
  --groups dag --elements 1000 --runs 3
python3 -B benchmarks/tabula.py BEFORE target/release/flux --rows 8192 --runs 3 \
  --native --generic --phases
```

The [benchmark directory](../benchmarks) also contains standalone
compiler, tacit, relational and REPL timings and independent correctness
oracles. Compare like workloads and opt into larger runs with explicit budgets.

An otherwise unconstrained direct `@:` source defaults to a sequence.
This is a current inference choice rather than a second execution route.
An expected container or an explicit `functor` constraint supplies the
evidence for a different or polymorphic source.
