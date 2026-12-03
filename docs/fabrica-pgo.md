# Fabrica 0.94.02: profile-guided build experiment

This tool builds an instrumented Flux executable, trains it, merges its
profiles, and builds a new executable from those exact profile bytes. The
result is a candidate to compare separately with Ferrum. It is not a
certified release and does not change Cargo's normal release profile. It
can be used independently of the Fabrica matrix driver; the default
candidate is provisional opt-level 3, ThinLTO, one codegen unit, and generic
CPU codegen. Change those explicit options once matrix evidence warrants it.

```sh
python3 -B tools/fabrica_pgo.py --dry-run --output target/fabrica-pgo-plan
rustup component add --toolchain 1.85.0 llvm-tools-preview
python3 -B tools/fabrica_pgo.py --preflight --output target/fabrica-pgo-check
python3 -B tools/fabrica_pgo.py --output target/fabrica-pgo-generic
python3 -B -m unittest discover -s tools -p test_fabrica_pgo.py
```

Use a clean Git checkout and Python 3.11 or later. Pass
`--toolchain-bin /path/to/bin` for an unpacked Cargo and Rust 1.85.0.
The tool queries that `rustc` for its sysroot and invokes the **absolute**
matching `llvm-profdata` from that sysroot. It refuses an absent or
mismatched tool rather than falling back to one on PATH.
`--dry-run` validates the inputs and reports the planned workload split
without consulting the compiler or LLVM; `--preflight` proves the pinned
tools are available without a build. Neither creates output.
`--offline` disables Cargo network access; `--cargo-home` supplies a cache
or vendored source configuration. The project and Cargo config may not
supply unrelated compiler/profile overrides.

The checked-in corpus uses separate training, tuning and held-out entry
points with fixed repository-authored expected stdout hashes. The default
seed covers scalar functions, exact arithmetic, tensor operations, relational
reconciliation, module loading, streams and effects. It includes untrained
held-out workload families with full small applications. Shared libraries
may be common across workloads; the split forbids reuse of entry paths or
entry file contents. A fixture must exit zero, match its stdout digest
and emit no diagnostics. Training repetitions are **not** claims about
LLVM profile weights or representative deployment; increase calibration
only on a machine with measured capacity and a suitable independent corpus.

Only training invocations receive an explicit `LLVM_PROFILE_FILE` path.
Their per-run raw files are checked for freshness and nonzero size before
merging. An untrained tuning or held-out workload never contributes profile
data. The tool verifies positive merged counts via `llvm-profdata show`,
rejects merge warnings and recognized LLVM profile incompatibility
warnings, and records missing-function warnings without claiming complete
coverage. Profile generation and profile use have separate fresh target
directories. `--cpu native` targets only this host; do not ship that result
as a portable executable.

The output receipt is `report.json`, with the exact source/lock/corpus
hashes, profile settings, Rust and LLVM identity, raw/merged profile hashes,
executable hashes, commands, and phase logs. A success receipt records
`profiled_candidate_checked` and still has `release_certified: false`.
Only a separate, matched reference run and held-out measurement can justify
switching a distribution build. An incomplete or failed run must not be
reused; patch the cause and choose another output directory.

This runner executes trusted Flux fixtures using the normal CLI from the
source root; it is not a filesystem or process sandbox. The supplied corpus
uses the repository's deterministic examples, including read-only input
files for held-out workloads. Review custom corpora before running them.
