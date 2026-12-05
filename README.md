# Flux

**Draft 0.89 Economia II**

Flux is a statically typed, array-oriented functional language for mathematical and data
analysis. It uses prefix notation, so `+ 2 3` adds 2 and 3. Scripts and the REPL share the
same checker and evaluator.

## Quickstart

With Rust 1.85 or newer, run this from the repository root.

```sh
cargo run --locked -- examples/basics/hello.flx
```

It prints `Salve, munde.` Install the CLI with `cargo install --locked --path .`. Use
`flux FILE` to run a script, `flux check FILE` to check it, or `flux repl` to try an
expression.

## A small program

```flux
sq => * . .
squares : [z] -> [z] => @: sq

!^ =>
    ! print (squares .. 1z 5z)
```

This prints `[1 4 9 16 25]`. Both dots in `sq` refer to its input. `@:` maps `sq` over
the range, and `!` runs the print action.

## Documentation

- Try a runnable program or browse by topic. [Example tour](examples/README.md)
- Look up syntax, types, library operations, and CLI commands.
  [Language reference](docs/specification.md)
- Find contributor checks and runtime limits.
  [Implementation guide](docs/implementation.md)
- Find CI requirements and measure performance. [Testing policy](TESTING.md) ·
  [Probatio VI evidence](docs/testing/README.md) · [Benchmark suite](benchmarks/README.md)
- Follow the VM qualification gates and blockers. [Transitus D](docs/transitus-d.md)
- Convert older source with a pinned tool. [Migration guide](docs/migration.md)
- Read about the design, type evidence, and release changes.
  [Design philosophy](docs/philosophy.md) ·
  [Type and evidence judgments](docs/type-evidence.md) · [Changelog](CHANGELOG.md)
