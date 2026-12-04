# Nucleus III: checked late operands without fusion

`action-form.flx` is a deliberately isolated producer witness for T.B.12.
Startup stores its inert action only. At force, the first print occurs before
the dimensions or elements are checked. The shared ordinary form kernel
consumes both returned operands in source order, admits its volume, and
returns the constructed array to its existing action continuation. The
outer action propagates the result, transposes the strided value and prints
it once. Both signed zeros and the resulting shape are significant.

The action proof admits only `form` from a strict dimension sequence and
strict primitive cells, not a fresh `Range`, dense reshape, or a
startup-only opcode. Source and register ownership are independently
verified. No ready or staged fusion is needed. This control isolates array
construction, before any lifted arithmetic.

The unchanged `benchmarks/nucleus_ii/staged-once.flx` is the combined
late-operand witness. The action produces its array, the caller propagates
and transposes the returned value, and then three authored unary
negations run. These calls have a distinct ordinary dense descriptor, admitted
only for the exact real-array `LeftArray`/numeric contract inside a verified
action image. The verifier rederives this mode, source and operand window.
The existing ready-fork proof retains priority where applicable.
The generic path has no ready attempt, staged activation or producer
replay.

The full HIR witness takes 59 work units with either policy and prints
`staged input` once, then `array [3 2] [0 -0 -1 -3 2 4]`. The strict
regression requires those exact observations through the VM, five ordinary
array dispatches with optimization off, and zero ready commits/replays
or reference entries under both policies.
Competing input-volume and view-permutation errors preserve the earlier
producer error; the full work sweep preserves the three original
innermost-to-outermost negation spans.

## Nucleus IV: checked value-only activation

For this exact checked action suffix, the optimized VM can retain the
result of the completed packed inner negation. The two later real
negations are an involution for every finite binary64 value, including
either sign of zero. The VM preserves both authored work charges and the
middle and outer scope settlement; it cannot revisit the producer or
publish a partial result. The optimized witness makes three actual array
dispatches and records one staged activation, not a ready-plan commit.
Controlled runs, nonpacked values and a tight memory allowance retain
the ordinary verified suffix. Post-commit failures propagate without
replay. This is not a general activation claim for arbitrary operators.

The repaired Compositio reference, under both optimization policies,
produces the following output at 35 work units:

```text
staged input
array [3 2] [-0 0 1 3 -2 -4]
```

`action-form-preview.flx` adds a no-startup contrast. A legacy contextual
`act.map` is authored before the newly admitted form; it must not grant the
later operation to developer Preview. Explicit VM should own the complete
program, while Preview keeps the original HIR root, at the same 41 work
units. The contextual-only control still qualifies for legacy Preview.
`negate-preview.flx` independently checks that an ordinary unary function
does not expand the legacy action-ownership domain even without a form.

The Rust tests check explicit HIR/VM output, work, strict ownership,
signed values, operand and shape-failure precedence, unforced suspension,
host authority, cancellation and work/elements/output limits. The Python
execution census describes the scope but does not prove execution.

```sh
cargo test --locked --lib -- action_form_tests ordinary_negate_tests
cargo test --locked --features backend-audit --test tooling nucleus_iii
python3 -B tools/transitus_census.py
```

`action-dense-read.flx` keeps the producer entirely inside the root. It forces
one local action, transposes its array, and then inspects `dim` and `,.` on
the same completed view. There are no eager initializers. The strictly
admitted ordinary reads preserve the shape `[3 2]`, flatten in logical
row-major order to `[-0 0 1 3 -2 -4]`, and retain the producer's single
printed line, signed zero, and the existing kernel charges. The reference
profile takes 48 work units. Exact metadata and operand windows are
re-derived by the verifier; sequence Flatten, other VM owner cohorts and
Preview keep their previous routes. Rank-zero and empty-axis controls,
an earlier producer failure, and resource limits exercise the same paths.
This fixture does not qualify the separate structure benchmark's eager
startup or its shaped named call.

On the combined B.04/B.12 integration, the separate unchanged
`benchmarks/transitus/structure.flx` is a cross-deliverable witness. Its
three eager matrix publications feed one checked shaped call and the two
late dense reads. The regression compares both optimizers against the
61-work HIR reference and checks explicit VM ownership with no reference
entries. It does not admit other eager products or broaden Preview.

`action-exact-root-read.flx` isolates the read suffix needed by several
numerical workloads without requiring their eager initializers. Exact named
`dim` bodies can read their own real or Boolean dense formal, and the action
can inspect matching real or Boolean coordinates and compare whole natural
sequences. The shared mechanisms preserve signed zero, strided access,
present false versus absence, rank-zero access, shape comparison, work,
and fatal absence after an authored output prefix. Exact source and operand
window checks remain in the verifier. This does not qualify the larger
packed or fused workloads, or extend Preview.
