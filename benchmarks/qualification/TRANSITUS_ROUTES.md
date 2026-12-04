# Transitus sampled entry routes

`transitus_routes.py` is a diagnostic companion to `transitus.py`, not
a second cutover gate. It cannot generate a production coverage receipt,
switch the runtime default, or declare the interpreter replaceable. It
distinguishes the ordinary and `run-hir` commands even though both carry
the same runtime audit label.

Build the candidate with `cargo build --locked --features backend-audit --lib
--bin flux`, and a matched reference without selecting Registrum. To include
embedding, compile the existing `transitus/probe.rs` against each matching
`libflux_lang.rlib`, as described in [Transitus](TRANSITUS.md). For example:

```sh
python3 -B benchmarks/qualification/transitus_routes.py reference/flux candidate/flux \
  --reference-probe reference/embed --candidate-probe candidate/embed \
  --registrum-preview --runs 11 > routes-preview.json
```

The sample covers closed scalar, reusable ordinary suspension and
structured fixtures through both script commands, `phases` and `profile`;
it also runs a multi-command REPL session and the matched embedding host probe. Both optimizer policies are checked. The preview
switch selects Registrum only through the CLI; embedding continues to use
the public API's current default. Without both embedding binaries, the report
explicitly marks that route unmeasured. A wrong outcome, malformed or missing
audit, stale appended audit, or an audit that changes observed behaviour
fails the diagnostic.

Use `--require-vm-only` instead of `--registrum-preview` to check the
sampled defaults. It exits nonzero if any observed execution enters HIR,
falls back, or declines admission, or if embedding is missing. A VM-only row
does not excuse fallback on another row of the same route. A successful
sample still cannot certify the independent static and production
reachability census required by `transitus.py --cutover`.

The report records digests, outcomes, validated per-execution counters
(including mixed and declined execution), and raw alternating paired timing
samples. Wall time includes process startup, preparation and protocol
overhead; `phases` timings are separately reported and have their own
contract. Profile comparison uses logical work and input/output bytes, not
allocator size or wall time. Audit collection is performed outside timing.
A single-source/debug readout answers a routing question, not a release
throughput question. Run the parser/observer tests with:

```sh
python3 -B benchmarks/qualification/transitus_routes_test.py
```
