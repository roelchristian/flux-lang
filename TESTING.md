# Testing Flux

## Where tests belong

Extend the existing test family that owns the behavior. Add integration
modules under existing Cargo targets unless compilation and linking
measurements justify a new target. Use named cases and include the source,
backend, and relevant policy in failures.

| Cargo target or location | Coverage |
| --- | --- |
| `tests/language/` | Syntax, types, callables, effects, and observable semantics |
| `tests/compiler/`, `src/compiler/` | Inference, resolution, lowering, and independent verification |
| `tests/data/`, `src/runtime/` | Standard library results, ordering, laziness, cancellation, and resource limits |
| `tests/tooling/`, `tests/examples/` | CLI, REPL, embedding, formatting, help, and runnable examples |
| `tests/oracles/`, `benchmarks/qualification/` | Independent oracles and backend ownership, equivalence, and performance gates |

## Admitting and replacing tests

Add a test for a public contract, a boundary, a reproduced defect, an
independent verification property, or a measurable resource guarantee. Use
`support::semantic` for in-process tests that compare optimization policies
after one preparation. Reserve CLI runs for entry points, process exit
status, argument handling, diagnostic rendering, and cross-route contracts
such as host authority and verified execution ownership. Use file-based
fixtures for local imports, export interfaces, and path admission.

For each removed assertion, identify the surviving check or explain why the
assertion imposed no enduring contract. Retain witnesses for forged HIR and
executable images, strict VM ownership and refusal, required absence of HIR
re-entry, host authority, replay, cancellation, first-fault order and spans,
exact arithmetic, allocation elimination, and resource budgets. Keep
independent oracles. When replacing a critical regression test, use a
targeted mutation or injected fault to verify the surviving assertion.

For suite comparisons, record source size, fixture and process counts,
toolchain, revision, profile, and command. Measure cold compilation, warm
execution, and memory separately. [Test census and measurement commands](docs/testing/census.md)

## CI tiers

### Tier I on PRs and pushes to main

Run these from the repository root. To run one integration target, use
`cargo +1.85.0 test --locked --test NAME`.

```sh
cargo +1.85.0 fmt --all -- --check
cargo +1.85.0 test --locked --all-targets
cargo +1.85.0 clippy --locked --all-targets -- -D warnings
```

CI runs formatting and Python contracts, default tests and Clippy, backend
audits, and release qualification in parallel on Ubuntu 24.04. The aggregate
`Rust 1.85 / ubuntu-latest` status requires all four jobs to pass. The ordinary
examples suite checks each registered example and a representative route
matrix. The audit job exercises `backend-audit` and the structural
`vm-only-qualification` build. [CI commands](.github/workflows/ci.yml)

### Tier II on PRs, on a schedule, and on demand

The release qualification job runs on every PR and push to main. The weekly
and manual runs use the same workflow. It checks all example routes and
optimization settings, 2,048 independent definitions, the four large tail
and callback regressions, and 32 generated numerical and relational cases.
It confirms each exact ignored test exists before running it.

```sh
cargo +1.85.0 test --locked --release --test examples corpus::every_public_example_preserves_its_contract_across_execution_routes -- --ignored --exact
cargo +1.85.0 test --locked --release --test compiler type_admission::many_independent_generic_definitions_do_not_share_a_cumulative_type_quota -- --ignored --exact
cargo +1.85.0 build --locked --release --bin flux
python3 -B tests/oracles/numerical_equivalence.py target/release/flux target/release/flux --cases 32
python3 -B tests/oracles/tabula_ii_oracle.py target/release/flux --cases 32 --exchange
```

Use the workflow for the exact data test names, Transitus calibration and
receipt refusal, independent oracles, process quotas, and artifact collection.
The numerical command above is a same-build policy calibration.
[Qualification commands](.github/workflows/qualification.yml)

### Tier III before a qualified release

Dispatch **Concordia V candidate evidence** with the full candidate SHA.
The Linux x64, Windows x64, and macOS arm64 jobs repeat the complete examples
matrix and all named scale cases. Archive the exact candidate, run and attempt,
toolchains, inputs, binaries, logs, and receipts before the 45-day artifacts
expire. [Candidate evidence](docs/concordia-v.md)

Release qualification also requires the independent HIR oracle and the
matched candidate, verified VM ownership and resource evidence, and
controlled performance results. Follow the pinned acceptance contract and
receipt workflows. [Transitus D](docs/transitus-d.md) ·
[Build receipts](docs/fabrica-receipt.md)
