# Astronomy: cross-matching a star catalogue and a survey

Run [the script](main.flx) from the repository root:

```sh
flux run-hir examples/applications/astronomy/main.flx
```

Match the [catalogue](../../data/catalogue.csv) to the [parallax survey](../../data/parallax.csv)
by star name and constellation. The first output, `(5, 6, 5)`, gives the
catalogue, raw survey and distinct survey counts. Vega's duplicate measurements
compare equal despite their different decimal scales.

Altair's constellation differs between files, so it does not match. Field C
matches without a measurement. The zero test row has a measurement but no
defined distance. For a positive parallax in milliarcseconds, compute
`1000 / parallax` parsecs exactly and round to two places: 2.64 pc for Sirius,
7.68 pc for Vega. The [manifest](../../manifest.json) has the full output.
