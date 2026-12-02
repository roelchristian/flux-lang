# Mensura: comparative source economy

This is one complete calibration program in eight implementations, including
Flux, rather than a contest between individual operators. Each program
contains the observations, derives two bad cases, validates the inputs, runs
the arithmetic only on a valid grid, and renders the result. No shared
adapter implements validation, math, or formatting for a target.

## Shared contract

A case contains readings for sensors 1 and 2 at periods 1 through 3. The
reference targets are 1,000 and 2,000 minor units. Validate the full sorted
coordinate grid before arithmetic, then reject any reading outside
±1,000,000. For the accepted case, print each sensor's sum of residuals,
the sum of all squared residuals, and the count strictly beyond ±50.
Use exact signed integers in this domain: a residual has magnitude at
most 1,002,000 and the sum of six squares is at most 6,024,024,000,000,
well within binary64's exact-integer range. Use 64-bit builds for the
fixed-width integer implementations.

The three frozen cases are shuffled valid data, a duplicate coordinate
replacing a missing one, and a coordinate-valid out-of-range reading.
The script's normal output contains three lines; the latter two are
deliberate handled rejections, not process errors. The Python standard-library
oracle derives the result independently by indexing coordinates, and the runner
requires exact stdout, empty stderr, and a successful exit without rewriting
target output. Only line endings are normalised. The optional executable
prefix is passed as arguments, not through a shell.

## Measured here

See [the recorded runs](report.md) for all-in UTF-8 bytes, Unicode scalars and
physical lines, including types, imports, data setup, validation, helpers,
and output. These metrics do not share a lexer across languages and should
not be treated as tokens, displayed glyph width, or concepts learned. The
SHA-256 prefix identifies the measured source. Runtime labels describe the
executables used; the runner does not infer or validate version labels.

The contract is a full fixed-grid computation, not a file ingestion benchmark.
For typed file I/O in Flux see [exact calibration analytics](../../examples/applications/exact-analytics/README.md).
In this comparison Polars performs a join; other variants use two known
targets. Flux describes its dense shape and uses a typed Result, which the
other implementations need not express the same way. The K3 entry uses
columns, while the row-oriented variants group or reshape rows after
validation. Their accounting includes these representation choices. The
results do not demonstrate general language rankings, native arbitrary
precision in every implementation, or runtime speed.

Flux is **not** the shortest program on this control. The compact array
variants do especially well at coordinate validation, while Flux has
separate tuple typing, shape-safe access, and typed-result handling. The evidence
supports investigating whether those boundaries can compose more directly,
not removing checked behavior to win on source length.

The Flux entry keeps targets and reduced totals dense and uses `arr.get` at
proved coordinates, replacing its three former `?? 0z` indexing fallbacks.
The sensor choice selects between two individually proved accesses; the
checker does not infer bounds from a computed conditional index. Grid and
range rejection still precede residual arithmetic. This experiment establishes
checked scalar access for known shapes; it does not establish dynamic index
refinements or a source-economy improvement: the complete program grows from
1,189 to 1,209 bytes and from 31 to 32 lines. The report records the rerun Flux
entry alongside the unchanged peers' previously verified sources.

## Reproduce

From the repository root after building Flux:

```sh
python3 -B benchmarks/mensura/compare.py --check-report --run flux 0.87 ./target/debug/flux
```

Repeat `--run NAME VERSION 'COMMAND PREFIX'` to test other installed tools.
The runner appends the copied source path and runs each program in an empty
temporary directory. Use an absolute path for a script or executable in
a multi-part prefix. Omitted peers are **Not run**; a requested peer that
cannot launch, times out, or disagrees with the oracle fails the run.
Default Linux CI runs the Flux/independent-oracle comparison and verifies that
the report's source counts and digests remain current. It does not rerun peers.

| Name | Recorded implementation | Command prefix |
|---|---|---|
| flux | Flux 0.87 | `flux` |
| j | [Jsoftware J 9.7.1 j64](https://www.jsoftware.com/download/j9.7/) | J's `jconsole`, not the Java tool |
| kona | [Kona/K3 at ac4e4c5](https://github.com/kevinlawler/kona/tree/ac4e4c515faf586520454c266619ce1fea650554), not q | `k -b 0` |
| bqn | [CBQN at 2bf102f](https://github.com/dzaima/CBQN/tree/2bf102f5868aa8aebf5f6888b73e705cb50b0049) | `BQN` (or `bqn`); this build disabled FFI |
| uiua | [Uiua 0.19.1](https://github.com/uiua-lang/uiua/releases/tag/0.19.1), command-line release | `uiua run --no-format` |
| haskell | [GHC 9.0.2](https://www.haskell.org/ghc/download_ghc_9_0_2.html), standard base | `runghc` |
| julia | [Julia 1.10.10](https://julialang.org/downloads/oldreleases/), base only | `julia --startup-file=no` |
| polars | CPython 3.12.16 with [Polars 1.35.2](https://pypi.org/project/polars/1.35.2/) | `python3` in the environment with Polars |
