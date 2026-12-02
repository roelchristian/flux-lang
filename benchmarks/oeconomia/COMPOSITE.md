# Oeconomia II: composite workloads

This corpus extends the original [twelve small pairs](report.md) with four complete workflows and two controls. Both spellings use canonical Flux. They share inputs and reference outputs but need not allocate or perform the same amount of work.

| Pair | Observable contract |
|---|---|
| Mathematical model | Multiply a 3×2 matrix by a 2×1 matrix; report shape, feature totals, signed residuals, squared loss, and material errors. |
| Reconciliation | Inner-join ledger lines to accounts, exclude an unmatched account, and preserve repeated account keys and equal-due order. Report exact minor-unit variances, exceptions, running balances, and an immutable summary. |
| Streaming analytics | Filter and square lazily, take three full rolling sums, drop the scan seed, and replay the prefix. Short and zero-demand results are empty. |
| Effectful settlement | Construct a suspended plan, then force it twice with the same ordered trace. Validate the first result via Optional. Explicitly run a failing Result action without invoking the success callback. |
| Symbolic callable control | Apply and reduce by the same binary subtraction under a word or a scoped symbolic name. Equal token counts are intentional. |
| Stream demand control | Take bounded prefixes from an infinite first branch without entering the failing second branch. Zero demand skips a plan whose first item fails; positive demand tests that failure. |

Run from the repository root:

```sh
cargo test --locked --test examples oeconomia -- --nocapture
python3 -B benchmarks/oeconomia/composite_oracle.py
```

The Rust tests independently validate checked HIR and compare each spelling against its reference stdout under both execution policies. The original suite retains its representative CLI checks; the composite suite adds no per-fixture CLI subprocesses. The negative demand test asserts a runtime-domain failure and the stdout prefix already emitted. The Python oracle independently checks the small expected outputs; it does not execute Flux.

## Measurement

See the [checked-in report](composite-report.md). Tokens, delimiter depth, named bindings and construct families use the original Oeconomia definitions. **Token characters** additionally sum the Unicode scalar lengths of authored token spans; inter-token whitespace and comments do not count, but whitespace within literals does. This is not raw file size.

Paired top-level `-- phase:` comments mark source slices; the harness checks matching phase names, identical input slices, and sums that reconcile with whole-file counts. The bridge total covers only phases explicitly tagged `bridge-`. Other phases are reported separately. These are source metrics, not estimates of runtime overhead. The shared harness also prints compiler and runtime observations without snapshotting timings or equating resource use across different spellings.

Regenerate the snapshot with `cargo test --locked --test examples composite_report_and_phase_accounting -- --nocapture`. Review the printed report before updating the snapshot.

## Findings on Flux 0.87

- All six pairs: **1,156 → 893 tokens (22.8% fewer)**. The four workflows alone: **964 → 701 (27.3% fewer)**. Tagged bridges: **503 → 336 (33.2% fewer)**.
- Reconciliation accounts for 155 of 263 tokens saved, including 117 in the join/projection phase. The compact spelling still has three separate projections from the joined rows. The [projection experiment](PROJECTION.md) compares a table bundle and direct paths against this unchanged baseline: the bundle adds source and logical work, while direct paths remove callback overhead. Direct pairwise transformation remains a separate experiment and must preserve length validation and evaluation order.
- Typed-result composition stays at 51 tokens in both forms; the ordinary action bind phase shrinks from 56 to 46. Compare the existing composed-action wrapper and pipeline against the explicit qualified implementation before proposing new syntax. Preserve explicit forcing and the distinction between propagating failure and passing the whole Result as a payload.
- The summary's record phase goes from 55 to 51 tokens. Evaluate field punning only when the replacement values already have useful names; otherwise extra bindings may offset the saving.
- The symbolic and stream demand controls save no tokens, but save 20 and 27 token characters respectively. Shorter names need not change grammatical cost.
- Runtime is separate from density. For these fixtures the canonical reconciliation and stream forms perform more logical work (401 vs 349, and 633 vs 593 units). Use the harness's observed-cost output to investigate the lowerings, not the token count to predict speed.

These numbers describe the selected workflows and spellings, not the absolute minimum source length or a proof of equivalence for every input.

For a cross-language fixed-grid control, see [Mensura](../mensura/README.md).
