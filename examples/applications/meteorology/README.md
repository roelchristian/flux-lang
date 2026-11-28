# Daily weather summaries

Run [the script](main.flx) from the repository root:

```sh
flux run-hir examples/applications/meteorology/main.flx
```

Read [observations](observations.csv) as a typed table. Blank measurements
are allowed. The quality rules reject invalid dates, empty stations,
temperatures outside −90 to 60 °C and negative rainfall. Malformed CSV or
nonnumeric measurement text is an input error.

Expect `(accepted, 7, rejected, 3)` and four station/date summaries. Each
includes row and observation counts, exact temperature statistics and
total rainfall. In the north summary for 2026-07-02, temperature is absent
(`?0`), but rainfall is an observed zero (`?1 0`). See the
[manifest](../../manifest.json) for the full output.
