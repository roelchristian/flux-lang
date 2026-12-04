# Independent correctness oracles

These standard-library Python programs check Flux against independent arithmetic,
coordinate, statistical and relational models. They belong to correctness testing;
performance measurements use `benchmarks/run.py`. The calculations deliberately
remain independent of Flux's implementation. Process invocation and environment
isolation reuse `benchmarks/harness/common.py` through `oracle_fixture.py`.

Build the CLI with `cargo build --locked --release`. CI runs:

```sh
python3 -B tests/oracles/numerical_equivalence.py target/release/flux target/release/flux --cases 2
python3 -B tests/oracles/algebra_oracle.py target/release/flux
python3 -B tests/oracles/spectrum_oracle.py target/release/flux
python3 -B tests/oracles/exactitudo.py target/release/flux --rows 32
python3 -B tests/oracles/tabula_ii_oracle.py target/release/flux --cases 2 --exchange
python3 -B tests/oracles/calibration.py target/release/flux
```

Use `--help` for optional coverage and independent baseline comparisons. Historical
syntax comparisons should use the scripts from the corresponding repository revision.

| Oracle | Correctness boundary |
| --- | --- |
| `numerical_equivalence.py` | Complete outputs, failure order, diagnostic origins and effects in both optimization policies |
| `algebra_oracle.py` | Exact linear systems and decomposition residuals |
| `spectrum_oracle.py` | Dense Jacobi and banded LDL references for discrete eigenvalues and residuals |
| `exactitudo.py` | Integer, rational and decimal output and logical-work agreement |
| `numeric_oracle.py`, `exact_numeric_oracle.py` | Bounded and wide exact/real conversions using Python integers, Fraction and Decimal |
| `mathesis_oracle.py`, `statistica_oracle.py` | Special functions, probability and statistical identities |
| `array_calculus.py` | Independent coordinate model for shape, axes, broadcasting and contraction |
| `tabula_ii_oracle.py` | Ordered relational semantics and portable data interchange |
| `machina_iii_oracle.py` | Dense execution parity, strict failures and resource cutoffs |
| `continuatio_oracle.py`, `actio_check.py` | Control-flow observations, effects, VM attribution and resource boundaries |
| `differential.py` | Current canonical specimens across two builds |
| `nary_tacit.py` | Explicit and tacit functions against exact arithmetic |
| `calibration.py` | Authored calibration application output |
| `composite.py`, `reconciliation.py`, `mathematical_examples.py` | Composite applications, reconciliation and mathematical example identities |

Authored regression fixtures live under `tests/fixtures`. Continuatio also references
the six canonical witnesses in `benchmarks/qualification/transitus` while VM
qualification remains active; this avoids keeping byte-identical fixtures twice.
