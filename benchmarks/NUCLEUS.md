# Nucleus: native-kernel admission and parity gate

Machina VII keeps checked data-parallel and collection kernels native. The
register machine should submit a previously verified call-site descriptor and
an ordered range of evaluated operands, not issue one instruction for each
numeric or collection element. Typed HIR remains independently admitted.
Nucleus adds no syntax or public executable format.

## Runtime boundary

Keep static, dynamic, and observational questions separate:

| At controlled executable lowering and independent verification | At execution |
| --- | --- |
| Identify the checked operation and its arity, argument roles, source origin, result, evidence and lift mode. | Evaluate authored operands exactly once and in order, using the compiled register range. |
| Identify invariant shape or storage constraints and safely precompute only a *candidate* native plan from admitted inputs. | Recheck actual layouts and any remaining shape, depth, budget and cancellation obligations before choosing a path. |
| Mark eligible direct, guarded-callback, or proven resumable calls. The native path does not supply effect authority. | Reuse the same operation kernel/host contract. Supply checked callback arguments through the established ABI and resume at an explicit continuation when supported. |

A descriptor must not bypass a native kernel's ordered entry checks or turn a
deferred value (a stream, query, or suspended action) into a demand/force.
Verify the operation, evidence, result, qualifier, and actual operand range
against the source-derived contract, not just against another output of the
same emitter; a forged descriptor must not reach native dispatch. Keep an
unsupported call on the checked reference route before executing any of its
operands. Once the VM claims a call, reconcile native completion or failure on
that path; do not fall back by reevaluating it.

The existing numerical planner's ready-input replay is narrower: it is
available only through its existing proof-controlled, speculative protocol.
A staged region or opaque callback that has performed language work cannot
be replayed. A cached *candidate* never establishes concrete layout, work,
memory, element limits, cancellation, or result-shape admission. Strict
generic contraction retains its mapping barrier; a stream partial consumer
does not demand unvisited callbacks, while a terminal query limit does not
silence a preceding failing stage.

The reference and register evaluators share the private post-operand
`KernelCallDescriptor` invocation seam. A VM island may lower selected dense
dot and matrix product calls, dense `arr.axes` view construction and
`arr.ravel` materialisation, deferred query source/limit/materialise calls,
and stream range/repeat/take/collect calls. The executable verifier checks
the source-bound operation, ordered register window, closed input
and result register types, lift mode and evidence. The closed type pool is
bounded and admits no actions, open rows, opaque nominal values or arbitrary
higher-order signatures. The VM uses the existing ordered native effect and
callback contracts; construction never demands a stream or runs a query.
Materialisation runs through the existing guarded native bridge and may ask
the current VM or reference backend for checked callbacks. It is not itself a
new resumable implementation.

The numerical DAG and projected-sort schedulers still run at their original
HIR stages. A VM callable can consume the value those schedules produced, but
does not execute arithmetic leaves from such regions ahead of proof and
resource admission. Unsupported bodies keep the reference route before
invocation. No fallback replays already-executed native calls.

Constructio admits these two dense operations only within the existing
closed register domain. The native implementation still checks the actual
one-based permutation and retains the view's backing, offset and strides;
materialisation follows logical row-major order, not backing storage order.
The `constructio` integration tests check strided, empty and rank-zero
values, complete diagnostics for a dynamic bad permutation, and continued
HIR execution for an array with nominal elements. Array formation and
sectioning used by those tests remain on the existing HIR path.

## Reproducible check

Build the two revisions with matching release settings on the same machine.
Keep the two executables, and record revision and build settings with the JSON.

```sh
python3 benchmarks/nucleus.py /path/to/reference/flux /path/to/candidate/flux \
  --candidate-registrum --require-native --runs 11 --max-slowdown 10 > nucleus.json
```

For pre-integration calibration, omit `--require-native` and
`--max-slowdown`. That checks the corpus, not the VM boundary. The instrumentation requires positive per-family execution counts from the
actual VM dispatch in `flux phases`:

- `nucleus_array_calls` for strided matrix contraction;
- `nucleus_relational_calls` for deferred-order materialisation;
- `nucleus_stream_calls` for the bounded, replayed stream.

Source occurrences, rejected candidates and ordinary reference dispatch do
not increment these counters. The contraction workflow has exactly one
matrix product. Its independent `packed_matrix_products` counter must be one
in the optimized policy (successful entry into the packed kernel) and zero
with optimization disabled. The pre-operand numerical workflow separately
requires at least 8,000 fused cells with optimisation, and no such fusion
without it. These counters distinguish actual packed execution from native
dispatch into a generic implementation and from preserving an independent
numerical optimisation. The packed-expression and fused-comparison sources
also require zero Nucleus dispatches: their tiny shape consumers stay on HIR
instead of paying for an executable image just to read array metadata. The
same sources and thresholds still exercise both dedicated packed fallbacks.

The harness verifies independent numeric outcomes and compares CLI exit
status, stdout and complete diagnostics, in both default and `run-hir` modes
and in both optimiser policies. It checks that the first failure is a runtime
error and precedes any subsequently pending output. It checks logical work
and admission on either side of the recorded work boundary. Tracked memory
and allocation peaks are recorded, not required to match: better physical
storage does not entitle a path to omit admission. The chosen throughput gate
is no more than 10% slowdown per optimized packed/fused probe, not an
aggregate that could hide a regression. Review all paired samples and rerun
noisy measurements before treating elapsed time as a decision.

The timed scripts emit no output, and the harness records parsing,
resolution, inference, elaboration, and execution medians separately. It
never turns on instrumentation in a timed sample. The current phase format
does not separate executable lowering; add a separate phase when that
boundary exists before attributing changes in evaluation to the kernel ABI.
Counters, source and binary digests, and individual evaluation samples are
preserved. No performance claim is warranted without positive VM and native
activation evidence from matching optimized builds. The small probes are not
proof of general parity: embedding cancellation, effect authority, forged
IR, and full suite coverage remain independent integration gates.
