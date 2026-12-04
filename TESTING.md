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

```sh
cargo +1.85.0 fmt --all -- --check
cargo +1.85.0 test --locked --all-targets
cargo +1.85.0 clippy --locked --all-targets -- -D warnings
```

Use the workflow for the complete Python/oracle command list. Run the relevant
family while editing, then the required gates before merging.

### Tier II: weekly, manually and on high-risk PRs

`.github/workflows/extended.yml` runs every Tuesday at 03:17 UTC and accepts
manual dispatch. Changes under `src/`, Cargo inputs, compiler/data/language tests,
shared fixture helpers, examples, `tests/oracles/` or `benchmarks/harness/` trigger
it on PRs. It runs the complete examples route/optimisation matrix and 32
generated sets of the independent numerical
and relational oracles, including interchange. Adding another compiler,
optimiser, VM, memory-accounting or native-kernel location requires extending
the path filters. Relevant new high-risk validation belongs in this tier.

```sh
cargo +1.85.0 test --locked --release --test examples corpus::every_public_example_preserves_its_contract_across_execution_routes -- --ignored --exact
cargo +1.85.0 build --locked --release --bin flux
python3 -B tests/oracles/numerical_equivalence.py target/release/flux target/release/flux --cases 32
python3 -B tests/oracles/tabula_ii_oracle.py target/release/flux --cases 32 --exchange
```

The numerical command compares optimisation policies against an independent
Python oracle using the same build in both binary positions. It is calibration,
not evidence from an independently built release baseline. Artifacts record the
actual revision, compiler identity, raw corpus log and JSON oracle outcomes.
The workflow checks that the exact ignored test exists before executing it.
Review failed scheduled runs and repair or explicitly track them; an ignored
test is retained qualification work, not permission to stop running it.

### Tier III: before a qualified release

Dispatch **Concordia V candidate evidence** with an immutable full candidate SHA.
It collects the existing Linux x64, Windows x64 and macOS arm64 evidence, build
receipts and backend audits. The platform jobs additionally run the complete
examples matrix and archive its logs separately; failure fails the matrix. The
candidate must include the named qualification test. See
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
