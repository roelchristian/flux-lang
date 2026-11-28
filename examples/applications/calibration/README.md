# Audit instrument calibration

The [measured](measured.csv) and [reference](reference.csv) fixtures hold seven
rows each, in exact decimal millimetres. Use a clean copy of the repository.
Run [the audit](audit.flx) from its own directory so the CSV paths resolve:

```sh
(cd examples/applications/calibration && flux check audit.flx && flux run-hir audit.flx)
```

Checking creates no file. Running prints `(8, 9, 5)`: raw inner-join pairs,
raw left-join rows and unique findings. It writes the rows in
[expected.csv](expected.csv) to `findings.csv`. Rerunning with the report in
place returns a typed existing-file error and leaves the file unchanged.

[`schema.flx`](schema.flx) defines the input types; [`matching.flx`](matching.flx)
counts joins and finds duplicates; [`findings.flx`](findings.flx) quarantines
ambiguous IDs before comparing readings and sorts the report by sample.

B differs by exactly 0.25 mm. C has no reference row; G has a reference row
with no reading. D lacks a measurement. E makes four raw pairs but one
finding. F's observed zero agrees with the reference despite its scale.
