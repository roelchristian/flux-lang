# Migrate older Flux source

Canonical source is the only input to ordinary Flux checking, formatting,
execution, inspection, and the REPL. Migration is explicit; a file that
parses with today's grammar may still have meant something different in
an older draft. Choose a source grammar using a known draft or commit,
not by seeing which parser succeeds. The old `--historical-syntax` switch
is rejected; `FLUX_HISTORICAL_SYNTAX` no longer changes source admission.

## Convert to the current draft

Use the [frozen converter](#frozen-converter-handoff), not the current
`flux` executable. These commands assume you set `ARCHIVED_FLUX` to its
absolute path. Its `--to current` means its own canonical draft (0.89).

```sh
"$ARCHIVED_FLUX" migrate --from 0.51 --to current ./ledger.flx
"$ARCHIVED_FLUX" migrate --from 0.51 --to current --graph ./ledger.flx
```

Specify the source draft explicitly. `--to current` (or the running tool’s draft)
selects the current canonical grammar. The selected source profile
applies to the whole import graph. These profiles are conservative readers,
not complete historical compilers.

| `--from` | Source profile |
| --- | --- |
| `0.40` | Concordia |
| `0.41` | Ordo |
| `0.42`–`0.45` | Signa through Constantia |
| `0.46`–`0.47` | Numerus and Vicinia |
| `0.48`–`0.51` | Vicinitas through the last pre-Textus draft |
| `0.52`–`0.71` | Textus through the last pre-Brevitas grammar |
| `0.72`–`0.77` | Brevitas through Potestas II |
| `0.85`, `0.86` | Preserve legacy tacit distinct by separating a singleton projection operand, e.g. `=. [.id]`. |
| `0.87` | Concordia IV, including multiline comments, earlier callee expressions, and compact seeded-operator operands. Separates older colon/empty-sequence boundaries as `: []`. |
| `0.88` | Applicatio. Retains counted application, rank and postfix derivatives, and the registered `@` callee grammar. |
| `current` | Current canonical source |

There is no faithful phase-specific reader for `0.78`–`0.84`: do not
supply a nearby profile to bypass that rejection. For unsupported drafts
or unrecognized constructs, use a revision appropriate to the source,
check the changed lexical boundaries, and migrate manually where needed.

The plain command emits checked root source only. It refuses if any
import would need edits. Use `--graph` if the import graph needs conversion:
its JSON object contains `root`, `from`, `to`, and a deterministic
`files` array of changed candidates as `{path, source}` pairs. Paths
identify the original absolute canonical paths. The converter checks all
candidates together, including import bindings, exported interfaces, and
checked execution evidence. A mismatch stops conversion. Neither mode
changes files or executes the program. Review output before applying it;
do not redirect over the input.

## Review a migration

Keep the source and its import graph under version control. Review each
candidate in its intended module location so relative imports and
lexical identities remain meaningful. When using an intermediate single-file
converter, convert affected dependencies first. Inspect the diff, check
the candidate with `flux check`, and use `flux fmt --check` before
adopting it. A plain `flux fmt` is not a migration.

Starting in Applicatio, the first operands of `@` and `@@` use the
registered callback grammar. Bare resolved callable names and selectors
refer to functions; write `@ (.handler row) x` or `@ (builder 3z) x` to
apply a computed function. Versioned migration derives grouping from the
old parser's callee spans and checks the translated program without
executing it. Explicit `&` references and value-bound functions still work.
The converter also separates newly reserved attached derivatives from
an old adjacent prefix operand, for example `total@: inc xs` becomes
`total @: inc xs` when the old application meant `total (@: inc xs)`.

Do not infer old semantics from current parse success. In particular, review:

- Authored statement semicolons, computational braces, and inline
  computational scopes. Use the [offside rules](specification.md#restricted-offside-syntax)
  and keep semicolons that delimit comprehension stages.
- An omitted old unary arity, especially a function returning a residual
  callable. Keep the original arity explicit if inference changes it.
- [Brevitas token boundaries](specification.md#brevitas-spelling-changes),
  including adjacent selectors, independent operators, and callback
  sections. Leave comments and literal contents alone.
- Shifted boundaries such as cardinality `# "text"`, a pipeline placeholder
  before a string `$ "text"`, and application to a sequence `@ [ … ]`.
- [Deprecated builtin spellings](specification.md#canonical-spelling-and-compatibility).
  Rewrite by resolved identity, not by search-and-replace: a local binding
  can shadow a spelling and carets still introduce type and failure forms.

For code with observable effects, compare behavior only against test copies
with controlled inputs. Never run a historical script merely to convert it.

## Historical tool

The [last pre-Canonica source revision](https://github.com/roelchristian/flux-lang/tree/00d2805582265ca939cc2fbb2d2a22e77d0b4778)
retains `--historical-syntax COMMAND` for reproducing older execution.
Build that revision in a separate trusted checkout
(`cargo build --locked --release`); use its executable by explicit path
rather than replacing the current `flux`. Choose the source's exact
revision instead if behavior changed between drafts. The current
executable does not accept historical execution.

## Intermediate conversion targets

For recovery, the following explicit source-only conversions remain available
only on the pinned tool. These commands target
older intermediate grammars, not the current draft; they do not run or
replace source files.

| Command | Purpose |
| --- | --- |
| `migrate --to 0.40 FILE` | Resolve and rewrite supported pre-Concordia builtin spellings. Review new imports and manually review ambiguous tacit hooks. |
| `migrate --to 0.41 FILE` | Convert older braces, scopes, separators and safe Concordia spellings to Ordo. Legacy anonymous operands and ambiguous scopes may need manual review. |
| `migrate --to 0.42 FILE` | Read canonical 0.41 and convert modifier spellings and compact token boundaries. |
| `migrate --to 0.45 FILE` | Read canonical 0.41, include Signa changes, and convert resolved array operations. Does not rewrite a shadowed name, `arr.reshape`, or effect composition. |
| `migrate --to 0.46 FILE` | Preserve pre-Numerus implicit unary arities where inference otherwise changes them. |
| `migrate --to 0.48 FILE` | Separate older Vicinia application before a literal `[` from the newer prefix-window token `@[`. |
| `migrate --to 0.52 FILE` | Read 0.51 lexical boundaries and separate compact cardinality or pipeline placeholder before a string. |

These commands do not cover every intermediate draft. If they succeed,
review their output, then use the corresponding `--from` profile for
forward conversion or complete the remaining edits manually.

### Attached shape and coordinate qualifiers

Mensura II reserves `#*[...]` for literal shape dimensions. To keep a
computed dimension in a previously adjacent operand, write `#* [n] values`
with a space. The same rule applies to an independent table operand:
`.: #[...]` is two authored forms, while `.:#[...]` requires statically
proved coordinates and never returns an optional value. Older versioned
readers separate these boundaries during forward migration.

## Maintainer boundary

The graph loader resolves identities, source locations, imports and limits.
Only migration tooling selects historical grammars or overlays authored
source. Canonical embedding, path loading and REPL preparation never pass a
historical graph reader. Expurgatio removes the embedded readers; the frozen converter retains them.
Before retiring a reader, pin a working converter, verify the old and new
graphs within that converter's generation, and independently admit the
candidate with the current compiler. Matching raw HIR across compiler
generations is not evidence of equivalence.

## Frozen converter handoff

The current `migrate` command reports this handoff and does not open input
files or launch an external binary. The pre-retirement converter is pinned to the
verified
[Economia II source tree](https://github.com/roelchristian/flux-lang/tree/f05bbde5e3da5532de3e7050b75d3c254a5cb82b).
Build it from a separate checkout with `cargo build --locked --release`
and use its binary by explicit path. The converter compares the
historical and converted graphs inside its own generation. Once the
candidate is ready for review, independently check it using the current
compiler before applying it to the original project. No converter is
downloaded or executed automatically by the current compiler.

The synthetic archive handoff gate checks one historical graph and one
0.88 source file with both binaries:

```sh
python3 -B tools/migration_archive/check.py PATH_TO_PINNED_FLUX PATH_TO_CURRENT_FLUX
```

The gate checks that conversion is deterministic and does not mutate
its input. Execution is limited to the gate's own synthetic fixtures.

The pinned tree also preserves the old lexer/profile and migration tests,
including its intermediate conversions, unsupported drafts, and checked
equivalence gates. From that checkout use `cargo test --locked --test tooling`
for conversion tests and `cargo test --locked --lib` for reader unit tests.

The old `table` native namespace is retired; its former 15 exports had
the same registered operation and arity as the corresponding `df`
members. Renaming only the imported namespace (`<< "df" : table`) keeps
the same lexical alias. `stats` and `statistics` are not removed or
automatically rewritten. Preserve unqualified `sd`, `stats.sd`, or
`statistics.sd` when an existing report requires the historical result.
For new calculations, import `stat` and use `stat.sd`. To migrate an
existing calculation intentionally, run the old and new calls on the
same already-evaluated data and recheck tolerances and stored baselines.
For example, `[10000000000000000r 10000000000000002r]` produces
`?1 1.4142135623730951` historically and `?1 1` under `stat.sd`.
This is a numerical method change, not an import or punctuation rewrite.

## Historical regression fixtures

The frozen tree also retains the historical lexer/layout/parser fixtures and
checks. Run `cargo test --locked --lib compiler::syntax` in that checkout to
reproduce them. The live compiler and its ordinary fixtures now use the same
canonical lexer, layout, parser and formatter; there is no test-only parser
profile. Recognition of retired spellings for diagnostics does not admit
historical programs.
