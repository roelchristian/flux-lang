# Oeconomia: source-economy corpus

Small workloads compare an expanded spelling with an idiomatic canonical spelling. Both are valid canonical Flux. These are paired programs, not a before/after migration or a claim that the two spellings have identical resource costs for every possible input.

| Task | Shared observable contract |
|---|---|
| Arithmetic | Sum squares greater than 100 in the same integer range |
| Tensor | Sum the first axis of the same dense matrix; print shape and values |
| Relational | Inner-join by ID, retain duplicates, sort by amount, print two projected columns |
| Recursion | Compute factorial with the same recursive recurrence and base case |
| Contextual | Compose two Optional stages; preserve absence |
| Effect | Construct a suspended action, then explicitly run it; print the same ordered trace |
| Inclusive scan | Produce ordered integer running balances, excluding the initial seed |
| Contraction | Compute and display the same ordered rectangular matrix product |
| Record bundle | Replace two immutable fields without changing the original record |
| Lift | Combine two suspended computations applicatively; preserve source-order effects |
| Clause | Count leaves with the same exhaustive recursive match |
| Symbol | Apply and reduce with the same operation under two lexical names |

Run `cargo test --locked --test examples oeconomia::report_matches_authored_source -- --nocapture` to regenerate the table for comparison with [report.md](report.md). The harness prepares each source form once as checked HIR and compares its status and exact host output with optimization enabled and disabled. Three representative CLI invocations retain coverage of file admission, ordinary execution and `run-hir`. When changing a fixture, review the printed metrics and update the checked-in table intentionally. This is not a wall-clock benchmark.

## Reading the measurements

- **Tokens:** Canonical lexer tokens in authored source. Whitespace, comments, and virtual layout tokens do not count; a literal emitted as one lexer token counts once.
- **Depth:** Maximum nesting of authored grouping or literal delimiters, including compound openers such as `[|` and `.{`; excludes indentation and delimiters inside string tokens.
- **Bindings:** Named declaration sites (value and tacit) outside authored grouping delimiters. Counts local named declarations too; excludes parameters, record fields and anonymous or pipeline scopes.
- **Construct families:** A set of lexical indicators from these workloads, not a count of language features or an exhaustive taxonomy. It records dense literals, comprehensions, fallible action scopes, tacit and bind pipelines, shared-key joins, explicit reification, tacit input, axis qualifications, attached mapped contraction, intrinsic inclusive and seeded scans, qualified library calls demonstrated here, higher-order application, attached projection paths, key qualifications, immutable edit bundles, applicative lifts, explicit matches, pattern clauses, and symbolic callables. A marker can signal a family without identifying which overload was selected.

An attached key or a symbolic name may be clearer without making its expression a token shorter. Prefer the short form when it preserves the intended order, shape and failure contract. Keep an explicit name or annotation when it explains the computation. Fewer tokens do not necessarily mean less visual nesting, fewer concepts to learn, or faster execution.

## Observed equivalence and cost

Run `cargo test --locked --test examples oeconomia::paired_sources_agree_in_checked_hir_and_both_execution_policies -- --nocapture` to print the observed-cost CSV. It records authored byte count, parser and compiler phase timings, expanded AST nodes and lambdas, HIR nodes/calls/closures/checked operation evidence, logical work, tracked peak allocation bytes and peak lexical frames. Timing is indicative only and peak bytes do not measure total process memory. The corpus deliberately does not require that compact and expanded spellings use identical amounts of work or memory. For a single checked source, the generic and optimized modes must agree on logical work.

Separate checks cover selected checked export types and callable arities, shape and action evidence recorded by the checked interface, source-attributed failures and their precedence, and completed effects under host cancellation. Pair equivalence is scoped to the fixture contract, not raw HIR equality or a proof for all inputs.

For full workflows and phase-level measurements, see [Oeconomia II](COMPOSITE.md).
