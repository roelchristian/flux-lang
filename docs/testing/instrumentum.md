# P.VI.03 — Instrumentum

Ordinary language fixtures now compile and execute once through the public Rust
embedding interface. `Fixture` keeps source in memory and creates its temporary
directory only when the test requests `path`, `write` or `cli`.

| Previous assertion or work | Surviving owner |
| --- | --- |
| `Fixture::accepts`: successful `check`, `hir`, `run-hir` and default execution for every standalone source | `parser::parse`, `semantic::prepare` and one production-default execution; the original expected output and zero status assertion remain in each semantic test |
| `accepts_canonical_script`: successful admission and two CLI executions | Same source execution path as `Fixture::accepts` |
| Per-fixture agreement between default CLI and `run-hir` | `tooling::syntax_policy::canonical_cli_embedding_and_repl_agree_on_source` now explicitly executes both CLI routes |
| Per-fixture input/effect ordering through the CLI and independently admitted HIR | `tooling::syntax_policy::source_hir_and_cli_preserve_ordered_input_effects` compares ordered console output and two input reads across prepared embedding, independently admitted HIR and both CLI routes; its admission check produces no effects |
| HIR debug rendering and canonical source interpretation | Existing syntax-policy parity witness still compares complete HIR dump line multisets and checks REPL interpretation |
| Fixture source and dependency files, cwd-sensitive behavior | Materialized fixtures retain the complete original `check`/`hir`/`run-hir`/default CLI matrix |
| Budget, optimizer and runtime-fault route guarantees | `canonical_admitted`, `canonical_execution_matrix`, `assert_canonical_runtime_success` and `assert_canonical_runtime_fault` are unchanged |
| Rejection diagnostic fragments and file spans | Source-only `rejects` and `rejects_canonical` preserve each fragment and render the structured frontend error against `main.flx`; path-dependent rejections retain CLI `check` |

In-memory execution injects console input and captures console output. It uses an
explicit production-default backend scope and the embedding API's default
resource policy. `support::semantic_options` preserves the suite's explicit
`FLUX_OPTIMIZE=0` or `FLUX_OPTIMIZE=1` selection, so Concordia's generic and
optimized validation passes exercise both policies; an absent setting selects
the production default. It does not change environment variables or the process
working directory. Each semantic fixture retains its original output assertion
and reports source with a useful diagnostic when admission or execution fails.

A scoped worker thread supplies an explicit 8 MiB stack for in-process fixtures,
matching the CLI main-thread allowance used by the Linux qualification baseline.
The libtest worker's usual 2 MiB stack is insufficient for the existing
64-argument application boundary witness. The fixture still runs its complete
source with its original assertion; no recursion or arity limit is relaxed.
Only borrowed source and console data cross into the worker. Backend selection
and optimizer policy are applied inside that worker, and a test panic is resumed
on the calling thread with its original payload. This adds one thread launch per
in-memory fixture, which must be included in timing measurements.

This change does not alter `support::assert_script`, which is used for local
module graphs and public interface contracts. It does not retire HIR/VM
qualification, resource-accounting, optimizer-equivalence or allocation tests.
Measured subprocess and timing reductions belong in the census receipts; source
call-site counts alone cannot establish the number of executed fixtures.

Ordinary negative source fixtures also avoid temporary files and CLI startup.
The shared `support::semantic::source_rejection` helper calls the same lexical
import discovery pass used by the module loader. Both language and data fixtures
use this single admission classifier. If discovery itself fails, that shared frontend error is authoritative:
the loader has not started resolving any imports. Otherwise the source path is
used only when every import is a native module found in the public builtin
registry. Local relative imports, missing or unknown modules and invalid source
import paths and explicit module-export interfaces retain CLI admission;
materialized fixtures retain it as well.
This classification uses parsed imports rather than matching strings or
maintaining a second list of builtin module names.

Source-only rejections parse and prepare in Script mode without execution,
retain the actual structured `Error` and render its complete diagnostic against
`main.flx` before checking the original expected fragments. The existing tooling
type-error witness compares path and CLI rendering exactly, and compares source
rendering after accounting only for the known root binding qualification
`bad` → `main.bad`. All other spans, categories and diagnostic details must
agree; the check requires status 1 with no output. The focused
`syntax_and_type_rejections_match_source_diagnostics_without_prior_effects`
witness covers syntax and type failures after an earlier suspended print,
requiring identical diagnostics, status 1 and no effects. REPL diagnostic
qualification remains in the existing type-error witness.
