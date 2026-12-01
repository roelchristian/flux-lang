# Flux

Flux is an executable mathematical notation: a statically typed, tacit-first,
array-oriented functional language for mathematics, data transformation and
general computation. Its strict prefix notation writes `+ 2 3` for addition.
**Draft 0.85 Oeconomia** uses the same checked interpreter for scripts and
the REPL.

The [Oeconomia corpus](benchmarks/oeconomia/README.md) checks that compact
programs have the same observable results as their expanded equivalents
and records how much source notation each uses.

## Quickstart

Use Rust 1.85 or newer. From the repository root:

```sh
cargo run --locked -- examples/basics/hello.flx
cargo install --locked --path .
```

The first command prints `Salve, munde.`; the second installs the CLI.

Run a file with `flux FILE`, validate it with `flux check FILE`, or open
`flux` and try `:view +/ [1 2 3]` or `:type / 1 3`. See the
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

Canonical syntax is the CLI default. For older code, migrate to 0.41
first, then use `flux migrate --to 0.45 FILE` to update modifier and array
spellings together. For compact cardinality or pipeline spellings in
0.51 source, run `flux migrate --to 0.52 FILE`. Migration prints a checked
candidate without editing the file. Select
`flux --historical-syntax` to run compatibility source without migrating it.
[Review Brevitas lexical boundaries](docs/specification.md#brevitas-spelling-changes)
by hand; the migration command has no Brevitas target.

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
- [Implementation guide](docs/implementation.md): contributor checks, benchmarks,
  and [host limits](docs/implementation.md#runtime-policy).
- [Changelog](CHANGELOG.md): release highlights.
