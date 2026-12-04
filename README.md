# Flux

Flux is an executable mathematical notation: a statically typed, tacit-first,
array-oriented functional language for checked mathematical and analytical
workflows. Its strict prefix notation writes `+ 2 3` for addition.
**Draft 0.89 Economia II** uses the same checked interpreter for scripts and
the REPL.

Flux’s focus is exact analysis over finite structured data, from checked input
to explicitly executed output. The [design contract](docs/philosophy.md)
distinguishes that goal from performance or production-readiness claims.

The [Transitus D — Consummatio contract](docs/transitus-d.md) bounds the
remaining VM cutover work with twelve mandatory gates and a finite blocker
register. Production cutover remains **NO-GO** pending qualification.

The [benchmark suite](benchmarks/README.md) measures runtime performance.
Semantic regressions and independent numerical oracles live in `tests/`.

## Quickstart

Use Rust 1.85 or newer. From the repository root:

```sh
cargo run --locked -- examples/basics/hello.flx
cargo install --locked --path .
```

The first command prints `Salve, munde.`; the second installs the CLI.

Run a file with `flux FILE`, validate it with `flux check FILE`, or open
the bundled interactive interpreter with `flux` or `flux repl`. The
interpreter keeps declarations between submissions and shows each expression's
value and checked type:

```text
flux> seed := 40z
flux> + seed 2z
42 : z
flux> :type / 1 3
q
flux> :quit
```

Terminal input has live Flux syntax highlighting, Tab completion, multiline
editing and in-memory history. Set `NO_COLOR` or `TERM=dumb` to disable
syntax colours. Piped input has no banner, prompts or syntax colours. The
interpreter is included in the installed `flux` executable. See the
[CLI and REPL reference](docs/specification.md#native-environment) for
formatting, native documentation and profiling.

For statistics, try
`flux examples/statistics/exact-summary.flx` for exact weighted summaries
or `flux examples/statistics/inference.flx` for real inference with an
explicit random stream. For Brevitas, try
[tacit and explicit pipelines](examples/basics/pipeline.flx),
[axis-qualified reductions](examples/mathematics/axis-reduction.flx), or
[deferred observations](examples/tables/deferred-observations.flx).
The [Brevitas crosswalk](docs/specification.md#brevitas-forms-at-a-glance)
compares the compact spellings with their expanded forms. For checked
constructor composition, see [nominal transformers](examples/modules/effects/nominal-transformers.flx)
and [nominal environments](examples/modules/effects/nominal-environments.flx).
[Ordered traversal](docs/specification.md#ordered-structural-traversal)
covers shape-preserving dense traversal and checked effect carriers. For
computed extents, independent batch frames, and explicit broadcast
contracts, try [shape frames](examples/mathematics/shape-frames.flx).

Scripts, imports, the REPL, and the Rust embedding use one canonical
syntax. See the [migration guide](docs/migration.md) for converting
older files without running or editing them, or for replaying them
with the pinned historical tool.

## A small program

```flux
sq => * . .
squares : [z] -> [z] => @: sq

!^ =>
    ! print (squares .. 1z 5z)
```

This prints `[1 4 9 16 25]`. Both tacit headers take one operand.
Lexical input use can infer higher arities, and `add/2 => + $1 $2`
explicitly fixes two operands.
In `sq`, both dots refer to its input; `squares` maps `sq` over the input
sequence with `@:`. `!` explicitly executes the print action.
See the [tacit algebra](docs/specification.md#tacit-function-algebra)
and [layout rules](docs/specification.md#restricted-offside-syntax).

## Documentation

- [Design and development philosophy](docs/philosophy.md): governing principles
  for the language and its development.
- [Example tour](examples/README.md): runnable programs from basics to applications.
- [Language reference](docs/specification.md): authoritative syntax and semantics.
- [Type and evidence judgments](docs/type-evidence.md): how checking composes type, shape, contextual, and effect evidence.
- [Implementation guide](docs/implementation.md): contributor checks, benchmarks,
  and [host limits](docs/implementation.md#runtime-policy).
- [Testing policy](TESTING.md): semantic ownership, regression admission and CI tiers;
  [Probatio VI evidence](docs/testing/README.md) records consolidation mappings and measurements.
- [Migration guide](docs/migration.md): convert older source or replay a pinned tool.
- [Changelog](CHANGELOG.md): release highlights.
