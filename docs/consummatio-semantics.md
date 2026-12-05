# Consummatio typed differential corpus (T.D.06)

`tools/consummatio_semantics.py` generates a deterministic typed corpus and
compares the **same candidate binary** with explicit independent HIR and
strict VM selection. It adds semantic counterexample collection to the
existing [Concordia](concordia-v.md) and [Transitus](../benchmarks/qualification/TRANSITUS.md)
gates. Its success does not establish full language coverage or authorize
T.13. The historical pinned HIR comparison remains a separate requirement;
same-revision HIR cannot replace that independent oracle.

Run from the checkout with an ordinary `backend-audit` build. A
`vm-only-qualification` build deliberately cannot provide the HIR arm.

```sh
python3 -B -m unittest discover -s tools -p test_consummatio_semantics.py
python3 -B tools/consummatio_semantics.py --generate-only \
    --seed 130013 --cases 48 --depth 3 --out /tmp/consummatio-generated
python3 -B tools/consummatio_semantics.py --binary target/debug/flux \
    --seed 130013 --cases 48 --depth 3 --out /tmp/consummatio-differential

# Add the actual pinned historical HIR artifact for its supported subset.
python3 -B tools/consummatio_semantics.py --binary target/debug/flux \
    --historical-binary /tmp/reference/release/flux \
    --historical-build-receipt /tmp/reference-ferrum-build.json \
    --seed 130013 --cases 48 --depth 3 --out /tmp/consummatio-with-history
```

The output directory must be new. Preserve previous evidence rather than
overwriting it. A debug binary is useful for engineering checks; production
qualification still requires the pinned clean release artifact and all
other acceptance gates. Default selection runs both optimizer policies and
three resource settings per source: ordinary limits, 8 work units and 32
work units. `--work-cutoffs` with no following integers selects only
ordinary limits. Counts, seeds, depth, policy selections and cutoffs remain
visible in the receipt. Selecting fewer cases does not qualify the omitted
compositions.

## What is generated and compared

The grammar checks types while constructing and reducing each AST. It
composes integers, decimals, binary reals (including signed zero), booleans,
typed sequences and Optionals through arithmetic, comparisons, selected
branches, tuples and record projection, captured closure calls, closure
mapping, seeded folds and exhaustive Optional matching. The four program
families print ordered effects around a value, force one suspended action
twice, deliberately divide by zero, or exercise exact-bit failure
precedence. The type of each subtree and the outer family survive shrinking.
Multiple seeds and increased depth explore further interactions; they do
not prove completeness.

Each source must first pass `flux check`. Failed admission is an
**unqualified generated program**, even if both evaluators would print the
same frontend diagnostic. A normal, unbudgeted value/repeated-force program
must succeed under HIR; expected error families must exhibit their declared
error. Unexpected identical runtime failures are unqualified too.

Every executing arm preserves raw status, stdout and stderr bytes in base64,
plus its independent backend audit. The comparator checks:

- Exact rendered value representations and ordered output, without numeric
  coercion or whitespace normalization.
- Exit status and complete source-attributed diagnostics, including ordered
  effect prefixes before a failure. Both arms use the same physical source
  file in the same working directory. No path or span is stripped.
- Equal logical work, input bytes and output bytes in the current HIR and
  VM audit records, including faults. Successful profile counters must
  match the audit, and the CLI and profile must agree on status, output
  and charges.
- Positive HIR-only execution with reference observation, and strict VM
  execution with zero HIR entries, fallbacks, unsupported routes or refused
  reference entries. The existing Transitus schema-2 validators also require
  a complete empty VM reference trace. Identical refusals, missing sidecars,
  malformed counters and timeouts cannot pass.

Physical allocations and process RSS are measured separately. The audit
snapshots the active resource ledgers when the evaluator finishes or
unwinds. Failed runs keep the authored diagnostic and effect prefix on
the ordinary profile route. The pinned historical CLI exposes logical
counters only for successful profiles. Cancellation, changing host grants,
and exhaustive language coverage still require separate evidence.

The optional historical arm requires a binary distinct from the candidate
and an actual `flux-ferrum-build-v1` receipt naming the pinned
`a507ce80dda58cb3b24b459bd1ca180fdb25e5f6` tree, matching binary digest,
clean locked release build, no features and the exact Rust 1.85.0 compiler
commit. The binary and receipt remain bound by digest through completion.
This is the same trusted build-receipt convention used by the existing
Transitus gate, not a cryptographic claim about arbitrary supplied binaries.

The old binary runs its original CLI without modern backend or audit flags.
Each source is independently admitted first. A historical frontend rejection
is recorded as an **unqualified supported-subset entry**, not an execution
comparison; current HIR/VM observations are still retained. Admitted inputs
run independently under both policies with the same file, stdin and limits.
Exact output, diagnostics, status, successful logical charges and CLI/profile
consistency compare against same-revision HIR. Historical discrepancies are
separate named issues and are never normalized or silently attributed to
later semantics. `historical_supported_subset` lists admitted and rejected
cases and its own verdict. A successful selected subset still does not
establish the complete historical mandatory corpus or release qualification.
Grammar version 1 declares no later-semantics exclusions; that empty
declaration is recorded separately as `historical_contract`. A later change
to the grammar needs an explicit compatibility review rather than treating
every historical difference as intentional.

Permanent startup regressions distilled from the generator live in
[`tests/tooling/consummatio_semantics.rs`](../tests/tooling/consummatio_semantics.rs).
They combine Optional startup with captured closures, aggregate values and
repeated suspended computation, compare every bounded logical work cutoff,
cancel at injected host effects, and replay prepared/readmitted execution
under changing host grants. These concrete regressions supplement the
generated CLI corpus; cancellation coverage remains bounded by the selected
host interactions.

The scheduler regressions in
[`contextual_map_tests.rs`](../src/runtime/engine/scalar_vm/contextual_map_tests.rs)
also compare every bounded work and controlled cancellation cutoff for
selected Optional/Result Map compositions under both optimizer policies.
They cover captured and partially applied callbacks, callback construction
before empty/failure shortcuts, deferred result-shape failures, and inert
native print actions with repeated forcing. An internal test passes an
externally retained typed failure through an actual verified VM body and
checks identical `Rc` ownership, payload, origin, propagation spans and
diagnostic, with zero callback and HIR entries. These selected regressions
do not make generated receipts or the complete cancellation contract
qualified automatically.

## Receipts and permanent regressions

The `flux-consummatio-semantics-v1` summary binds the binary digest, collector
digest, complete source snapshot, exact checkout revision and dirty-tree
state before and after the run. A changed binary or source tree makes the
aggregate unqualified. This is engineering provenance: it does not assert
that an arbitrary binary was built from those sources. Release build
receipts and independent review are still required.

The receipt retains every observed row and failure. It always sets
`release_qualification: false`. `pass` means that all **enumerated** rows
agreed with admissible ownership evidence; `fail` means a reproducible
difference or invalid ownership was observed. Missing, interrupted,
unexpected oracle or changed-source evidence is `unqualified`. Generate
only is `not-run`. Exit status is 0 for `pass`/`not-run` and 1 for
`fail`/`unqualified`; argument errors exit 2.

Each executed row also reports `evidence_status` and
`unqualified_evidence`. Equal outputs with absent, malformed or truncated
audit evidence, missing charge counters, or missing successful profile
counters are unqualified.
Structurally validated positive forbidden counters establish failed
ownership. An observed difference and a separate proof gap remain visible
together: the row fails and its evidence is still explicitly unqualified.
Raw invalid audit captures are bounded by the existing Transitus size limit.

For a failed row the reducer tries up to `--shrink-steps` (default 30)
smaller, type-preserving expressions. It keeps the optimizer policy,
resource settings, outer program family and exact list of discrepancy
categories. Thus a diagnostic difference cannot be reduced to a different
ownership-only failure. This is a bounded reproducer reduction, not proof
that all remaining symptoms have one root cause. A zero budget still emits
the original reproducer.

Each failure emits a `.flx` file and a
`flux-consummatio-counterexample-v1` JSON receipt under `failures/`. The
receipt preserves original and reduced observations, source digests,
settings, attempt count and AST sizes. To reproduce it directly, use the
recorded binary with `--backend hir` and `--backend vm`, `FLUX_OPTIMIZE` and
the receipt's resource settings against that file; audit flags from the
recorded observations reestablish ownership evidence. Once remediated, copy
the minimized source into the repository's regression fixtures and assert
the intended value/error, logical accounting and strict ownership through
the existing Rust test helpers. The tool never silently accepts a failing
program as a permanent expected failure.
