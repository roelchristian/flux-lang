# Migrate older Flux source

Choose the source draft from the project's history. Code can parse under today's grammar
and have a different meaning there. Use the pinned converter to prepare candidates, then
use the current CLI to check them.

## Frozen converter handoff

In a separate checkout of the pinned Economia II revision, run
`cargo build --locked --release`. Set `ARCHIVED_FLUX` to the absolute path of that
checkout's `target/release/flux`. The current CLI's `migrate` command points here. The
archived converter's `--to current` means its own draft, 0.89.
[Pinned checkout](https://github.com/roelchristian/flux-lang/tree/f05bbde5e3da5532de3e7050b75d3c254a5cb82b)

## Convert to the current draft

For a project written in draft 0.51, run one of these commands from the project directory.

```sh
"$ARCHIVED_FLUX" migrate --from 0.51 --to current ./ledger.flx
"$ARCHIVED_FLUX" migrate --from 0.51 --to current --graph ./ledger.flx
```

The first prints checked root source and stops if an import needs edits. With `--graph`,
the converter prints a JSON object with `root`, `from`, `to`, and a deterministic
`files` array of changed `{path, source}` entries. Paths are absolute. The converter
checks the graph as a unit, including imports, exports, and execution evidence. Both modes
write candidates to stdout without editing or evaluating the project.

| `--from` | Source profile |
| --- | --- |
| `0.40` | Concordia |
| `0.41` | Ordo |
| `0.42`–`0.45` | Signa through Constantia |
| `0.46`–`0.47` | Numerus and Vicinia |
| `0.48`–`0.51` | Vicinitas through the last pre-Textus draft |
| `0.52`–`0.71` | Textus through the last pre-Brevitas grammar |
| `0.72`–`0.77` | Brevitas through Potestas II |
| `0.85`–`0.86` | Oeconomia and Canonica |
| `0.87` | Concordia IV |
| `0.88` | Applicatio |
| `current` | The converter's canonical grammar |

One profile applies to the whole import graph. Drafts `0.78`–`0.84` require a revision
appropriate to the source and may need manual edits.

## Review a migration

Put candidates in a project copy at the original relative paths so imports resolve. Review
the diff and run `flux check ./ledger.flx` and `flux fmt --check ./ledger.flx` with the
current CLI. If formatting differs, `flux fmt` prints a formatted version for review.
Convert dependencies first when using an intermediate single-file converter. Compare
programs with effects using test copies and controlled inputs.

- Replace computational braces and statement semicolons with indented blocks. Keep
  semicolons between comprehension stages.
  [Layout](specification.md#restricted-offside-syntax)
- Preserve comments and literal contents. Separate independent tokens, such as `# "text"`, `$ "text"`, `@ [ … ]`, and legacy distinct with a singleton projection `=. [.id]`.
  [Token boundaries](specification.md#brevitas-spelling-changes)
- Spell the original unary arity explicitly if it would infer differently. From 0.88,
  group computed callees such as `@ (builder 3z) x`. The converter uses the source
  draft's parsed grouping and separates newly attached derivatives such as
  `total @: inc xs` where required.
  [Application](specification.md#ordinary-callback-positions-and-counted-application)
- Follow the resolved operation when a local name shadows a builtin. Rename the retired
  `table` namespace to `df` while retaining any alias, as in `<< "df" : table`.
  [Renamed builtins](specification.md#canonical-spelling-and-compatibility)
- Keep `sd`, `stats.sd`, or `statistics.sd` if the historical rounding matters. Recheck
  stored outputs and tolerances before adopting `stat.sd`.
  [Statistics compatibility](specification.md#statistical-compatibility-operations)

## Historical tool

To replay older code, use a binary built from the source's exact revision. The last
pre-Canonica checkout supports `--historical-syntax COMMAND` for its historical grammar.
Build it separately with `cargo build --locked --release` and invoke it by path.
[Pre-Canonica checkout](https://github.com/roelchristian/flux-lang/tree/00d2805582265ca939cc2fbb2d2a22e77d0b4778)

## Intermediate conversion targets

Run `"$ARCHIVED_FLUX" migrate --to VERSION FILE` to print an intermediate candidate.
Review the output before passing it to a forward conversion.

| Target | Rewrite |
| --- | --- |
| `0.40` | Pre-Concordia builtin names. Review imports and ambiguous tacit hooks. |
| `0.41` | Computational braces, scopes, and separators. Review ambiguous scopes and anonymous operands. |
| `0.42` | Modifier spellings and token boundaries in 0.41 source. |
| `0.45` | Signa changes and resolved array operations in 0.41 source. Preserves shadowed names, `arr.reshape`, and effect composition. |
| `0.46` | Pre-Numerus inferred unary arities. |
| `0.48` | Older application that would fuse with a literal `[` as the prefix-window token `@[`. |
| `0.52` | Compact cardinality or pipeline input before a string in 0.51 source. |

### Attached shape and coordinate qualifiers

Keep the space in `#* [n] values` for a computed shape and in `.: #[…]` for an independent
table operand. The attached forms `#*[…]` and `.:#[…]` require literal dimensions or
proved coordinates, respectively.

## Maintainer boundary

The archived converter compares the original and converted graphs within its own
generation. Check candidates independently with the current compiler. Ordinary loading,
checking, formatting, and execution use canonical syntax.

```sh
python3 -B tools/migration_archive/check.py PATH_TO_PINNED_FLUX PATH_TO_CURRENT_FLUX
```

The handoff check exercises deterministic conversion and verifies that the archive
preserves its inputs. It executes only its synthetic fixtures.

## Historical regression fixtures

Run `cargo test --locked --test tooling` and `cargo test --locked --lib` in the pinned
checkout to reproduce the historical converter and reader checks.
