# Test census and measurements

Run these commands from the repository root. `source` counts Rust test
sources, assertions, fixtures, and launch call sites. The revision form reads
a committed Git tree. The working-tree form includes unignored additions.
Use traced runs for actual process counts.

```sh
python3 -B tools/test_census.py source --revision BASE --output /tmp/baseline.json
python3 -B tools/test_census.py source --output /tmp/current.json
python3 -B -m unittest discover -s tools -p test_test_census.py
```

Use a fresh target directory for compilation and reuse it for warm execution.
Compare revisions with the same Rust toolchain, profile, parallelism, inputs,
and machine. The receipts record Git identity, build settings, command
output, status, elapsed time, CPU time, and individual process peak RSS.

```sh
python3 -B tools/test_census.py measure --label cold-test-build \
  --toolchain "$(rustc +1.85.0 --version)" --output /tmp/cold-build.json -- \
  env CARGO_TARGET_DIR=/tmp/flux-census-cold cargo +1.85.0 test --locked --all-targets --no-run

python3 -B tools/test_census.py measure --label warm-suite --samples 3 \
  --toolchain "$(rustc +1.85.0 --version)" --output /tmp/warm-suite.json -- \
  env CARGO_TARGET_DIR=/tmp/flux-census-cold cargo +1.85.0 test --locked --all-targets

python3 -B tools/test_census.py measure --label individual-language --libtest \
  --output /tmp/individual-language.json -- /tmp/flux-census-cold/debug/deps/language-HASH

python3 -B tools/test_census.py measure --label traced-suite --trace-exec \
  --output /tmp/launches.json -- \
  env CARGO_TARGET_DIR=/tmp/flux-census-cold cargo +1.85.0 test --locked --all-targets

python3 -B tools/test_census.py measure --label warm-suite-memory \
  --process-tree-memory --memory-sample-interval 0.05 \
  --toolchain "$(rustc +1.85.0 --version)" --output /tmp/warm-suite-memory.json -- \
  env CARGO_TARGET_DIR=/tmp/flux-census-cold cargo +1.85.0 test --locked --all-targets
```

`--libtest` runs listed test cases serially and includes the startup of each
test executable. `--trace-exec` requires strace and ptrace permission. Use
the Flux executable's successful launch counts only when `trace_valid`
is true. Linux can use `--trace-seccomp-bpf` with `--trace-exec` to filter
unrelated system calls. Compare trace timings separately from untraced runs.

On Linux, `--process-tree-memory` samples aggregate resident memory
through `/proc`. Shared pages count once per mapping and short-lived peaks
can fall between samples. Compare runs at the same sampling interval.

[Testing policy](../../TESTING.md) ·
[Historical assertion maps and measurement receipts](https://github.com/roelchristian/flux-lang/tree/06a59f2c4cbf5a0795f808a63b2f7d4c9b3ca95d/docs/testing)
