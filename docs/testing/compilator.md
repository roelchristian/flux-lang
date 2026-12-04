# P.VI.07 — Builtin registry and executable witnesses

This is a bounded first separation of registry coverage from execution semantics.
`tests/compiler/builtin_coverage.rs` now owns only the runtime registry completeness
check. It imports the tables actually executed by
`tests/compiler/builtin_witnesses.rs`; there is no second handwritten list of the
operations in those tables. The inventory retains explicit references to external
witnesses for internal operations and reports missing and stale registry entries
separately.

## Assertion mapping

| Previous assertion | Surviving assertion |
| --- | --- |
| `builtin_coverage::every_runtime_registry_entry_has_a_strict_fixture` | Same test and same covered operation set; clearer missing/stale diagnostics. The repeated `\0derivatio.sum-axes` set insertion was removed. |
| Tables and operation execution tests in `builtin_coverage.rs` | Identical table entries and assertions in `builtin_witnesses.rs`. |
| `assert_cases_with` successful `run-hir` process and printed result | Checked public `run_source_with_options` result, zero status and identical expected stdout, with operation/expression attribution on failures. |
| Filesystem writes, binary magic, typed failures, module aliases, unsupported operation route refusal, REPL and AST checks | Retained unchanged in `builtin_witnesses.rs`. |

The shared pure-table runner previously created a directory and launched Flux for
every table row. It now compiles and runs each row in process. The shared
`support::semantic_options()` selector preserves `FLUX_OPTIMIZE=0` and `1`
qualification runs (absent means optimized; invalid values fail). Resource limits
remain explicit in their dedicated tests. Each witness scopes
`ExecutionBackend::Default`, matching the CLI helper's removal of ambient backend
selectors. The fixtures use
standard modules and injected definitions, with no relative external imports,
filesystem access or CLI configuration. Errors remain failures; the table runner
still accumulates attributable operation/expression diagnostics rather than
stopping at an anonymous first row. Admission, typed runtime diagnostic and
filesystem effect tests retain their explicit routes.

Validation commands:

```sh
cargo +1.85.0 test --locked --test compiler builtin_coverage
cargo +1.85.0 test --locked --test compiler builtin_witnesses
cargo +1.85.0 clippy --locked --test compiler -- -D warnings
```

No executable witness was deleted. This change does **not** establish that each
witness is the permanent authoritative semantic case for its operation. Moving
the remaining runtime cases into standard library semantic families, linking
registry evidence to those families, and classifying compiler inference/HIR
assertions still require assertion-level review. The tables remain together for
that review; their execution cost no longer includes one subprocess per row.
