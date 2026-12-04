# Testing Flux

The suite protects public language behaviour, compiler verification, runtime
safety and measured resource contracts. A smaller suite is useful when its
failures are attributable and it still detects the defects it replaced.
Probatio VI starts from `b174e44e76b60b4f2216bdaf46ddd76be99978f7`.
The checked HIR evaluator remains the production baseline; VM qualification is
still in progress.

## Where tests belong

These are conceptual owners, not a requirement for six Cargo binaries. Keep the
existing integration targets until compilation and linking measurements justify
changing them.

| Category | Guarantees | Current locations |
| --- | --- | --- |
| Language conformance | Syntax, types, callables, effects and observable semantics | `tests/language/`, compiler unit tests |
| Compiler correctness | Inference, resolution, lowering, executable verification | `tests/compiler/`, `src/compiler/` |
| Runtime contracts | Ordering, cancellation, limits, laziness and memory safety | `src/runtime/`, relevant `tests/data/` cases |
| Standard library | Mathematics, statistics, collections, relations and I/O | `tests/data/`, independent `tests/oracles/` witnesses |
| Public interfaces | CLI, REPL, embedding, formatter and documentation | `tests/tooling/`, `tests/examples/` |
| Qualification | Backend ownership/equivalence, independent oracles and performance gates | `backend_audit`, `probatio_reference`, Transitus and measurement harnesses |

Prefer the existing semantic family over a new module named after a development
programme. Historical names are migration candidates, not evidence that their
assertions are obsolete. Bounded P.VI.04–07 slices consolidate formatter,
statistics and action-context families and separate builtin inventory from
executable witnesses. Broader consolidation of language, numeric, effects and
compiler families still requires assertion-level review.

## Admitting and replacing tests

Every new test must establish at least one of:

- A new public semantic guarantee.
- A previously uncovered boundary condition.
- Reproduction of an actual defect.
- An independent verification property.
- A measurable performance or resource contract.

Extend an existing family when it owns that guarantee. Give table cases stable
names and include the case name, source and relevant policy in failures. A large
matrix must justify its executions; moving work inside a loop does not reduce
its cost. Prefer semantic laws with directed witnesses for signed zero, empty
axes, aliasing, overflow, competing faults, cancellation and irregular layouts.

Ordinary semantic fixtures should use the in-process API. CLI tests own argument
parsing, route selection, effects, diagnostics and exit status. Retain explicit
cross-route cases when admission, host authority, execution ownership or
optimiser policy is the property under test. Budget and route tests must not be
silently converted to one unconstrained execution.

Use `support::semantic` for ordinary policy-equivalence fixtures: it prepares and
verifies once, then compares optimized/generic status, output and complete fault
evidence. Its explicit CLI qualification helpers own policy translation and
entry-point agreement. Source-only rejection helpers use parsed imports and
preserve path admission for local/unknown modules and export interfaces. Pure
builtin families may share compilation only when every row retains its expected
result and a failed batch remains attributable to individual witnesses.

Each consolidation change must map removed assertions to surviving tests or
explain why the assertion imposed no enduring contract. Record source size,
fixture and process counts as well as function counts. Report measured cold
compilation, warm execution, peak memory and slow tests separately from static
estimates; specify the revision, toolchain, profile and command. Do not call a
build cold unless it used a fresh target directory. Use selected mutations or
fault injection to demonstrate that critical surviving witnesses detect their
original defects. Line coverage alone does not establish equivalent coverage.

Assertions about allocations, work or instructions need a stated contract.
Keep allocation-elimination and resource-ceiling guarantees. Transition-specific
instruction counts remain useful qualification evidence until that transition
is complete; revise them only with equivalent evidence for ownership, absence
of HIR re-entry, accounting and failure behaviour.

## CI tiers

### Tier I: every commit and PR

`.github/workflows/ci.yml` runs Rust 1.85 formatting, all-target tests, Clippy,
execution-ownership and census tooling checks, backend audit, a release build,
numerical equivalence smoke, independent algebra/spectrum residuals, interchange,
the exact calibration oracle, Linux process quotas and the Transitus fail-closed
gate.
The ordinary examples suite retains every registered example and its manifest
output/effect contract, plus a representative route matrix. None of the existing
critical gates is waived by adding the other tiers.

Type admission keeps forged-HIR, illegal-expansion and per-type complexity
rejections in this tier. A fast noncumulative-quota law admits 64 independently
typed identities with tuple width 128: their aggregate type nodes exceed 16,384,
while each individual type remains bounded. The original 2,048 independent
generic definitions remain an explicit scale qualification in Tiers II and III.

Tail and callback laws retain small and medium witnesses in Tier I: curried
fold/scan/reduce work and frame limits at 10 and 1,000 steps, mutual tail calls
at 1,024 steps, and callback frame/work/memory laws at 100 and 1,024 steps.
The original 100,000-step curried fold and mutual-tail witnesses and both
120,000-step callback witnesses remain mandatory scale qualification in Tiers
II and III, with their original outputs, budgets and assertions.

```sh
cargo +1.85.0 fmt --all -- --check
cargo +1.85.0 test --locked --all-targets
cargo +1.85.0 clippy --locked --all-targets -- -D warnings
```

Use the workflow for the complete Python/oracle command list. Run the relevant
family while editing, then the required gates before merging.

PR CI runs formatting/Python contracts, default Rust tests and Clippy, backend
audit, and release qualification in parallel. The final
`Rust 1.85 / ubuntu-latest` check retains its existing status name for repository
rules, but all lanes use pinned Ubuntu 24.04. It fails unless every lane succeeds,
including qualification. Superseded PR runs are cancelled; pushes to main are
not cancelled by a newer push.

Rust 1.85 remains pinned. CI omits development/test debug symbols and incremental
compilation; debug assertions and overflow checks retain their normal settings.
The shared setup action restores compatible dependency caches by lane, platform,
toolchain, Cargo inputs and build environment. Only successful pushes to main
save shared caches; PRs restore them and still execute every check. Workspace
crates are rebuilt. Cache hits do not stand in for test evidence.

All Python tools, measurement and qualification contract suites run on every
PR, including Fabrica driver/ELF and Concordia receipt negative cases. The
focused benchmark and Fabrica workflows remain available for manual diagnosis.
Their Linux tool prerequisites are checked before discovery, so missing ELF
tools cannot silently turn those checks into skips.

### Tier II: every PR, weekly and manually

`.github/workflows/qualification.yml` runs once from the main CI workflow on
**every PR and push to main**, sharing one release build with Tier I's release
checks. `.github/workflows/extended.yml` calls the same workflow every Tuesday
at 03:17 UTC and on manual dispatch. There are no PR path filters to maintain.
It runs the complete examples route/optimisation matrix, the original
2,048-definition type-admission scale test, four original large tail/callback
witnesses, and 32 generated sets of the independent numerical and relational
oracles, including interchange. Relevant new high-risk validation belongs in
this shared qualification workflow.

```sh
cargo +1.85.0 test --locked --release --test examples corpus::every_public_example_preserves_its_contract_across_execution_routes -- --ignored --exact
cargo +1.85.0 test --locked --release --test compiler type_admission::many_independent_generic_definitions_do_not_share_a_cumulative_type_quota -- --ignored --exact
cargo +1.85.0 build --locked --release --bin flux
python3 -B tests/oracles/numerical_equivalence.py target/release/flux target/release/flux --cases 32
python3 -B tests/oracles/tabula_ii_oracle.py target/release/flux --cases 32 --exchange
```

The numerical command compares optimisation policies against an independent
Python oracle using the same build in both binary positions. It is calibration,
not evidence from an independently built release baseline. Artifacts record the
actual revision, compiler identity, raw corpus log and JSON oracle outcomes.
The workflow checks that each exact ignored test exists before executing it.
Review failed scheduled runs and repair or explicitly track them; an ignored
test is retained qualification work, not permission to stop running it.
The four named data scale cases are listed explicitly in the workflow and in
[`docs/testing/disciplina.md`](docs/testing/disciplina.md). Their test binary is
compiled once and reused; each case is checked and run with `--ignored --exact`.

### Tier III: before a qualified release

Dispatch **Concordia V candidate evidence** with an immutable full candidate SHA.
It collects the existing Linux x64, Windows x64 and macOS arm64 evidence, build
receipts and backend audits. The platform jobs additionally run the complete
examples matrix, the 2,048-definition type-admission case and all four tail/callback
scale cases, archiving their logs separately; failure fails the matrix. The
candidate must include every named qualification test. Moving scale tests out
of the ordinary all-target invocation does not waive their acceptance criteria. See
[`docs/concordia-v.md`](docs/concordia-v.md) for provenance and archive rules.

A successful hosted workflow is only part of release qualification. The release
record must also identify the matched independent HIR oracle and candidate,
complete VM closure/execution-ownership and resource evidence, and controlled
performance results meeting the existing thresholds. Follow the Transitus and
Fabrica receipt requirements; their gates remain authoritative. Missing,
cancelled, stale or incomplete evidence fails qualification. Archive exact
candidate/run/attempt, inputs, binaries, toolchains, logs and receipts before
the 45-day workflow artifacts expire.

HIR/executable-image verification, forged instruction/provenance/type rejection,
strict VM refusal, repeated-effect prevention, fallback detection, cancellation,
first-fault precedence, host/filesystem authority, exact arithmetic, independent
numerical oracles and genuine allocation-elimination tests remain protected.
P.VI.09 retirement of completed transition witnesses depends on the T.13/T.14
cutover requirements; this programme does not declare them complete.

## Programme evidence

See `docs/testing/` for the reproducible census and each implemented slice's
assertion mapping. The proposed file, byte and execution reduction targets are
engineering goals until measurements and retained regression evidence support
them. No count target justifies deleting a protected contract.
