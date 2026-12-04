# Probatio VI census

The immutable source baseline is [baseline-b174e44.json](baseline-b174e44.json),
generated from `b174e44e76b60b4f2216bdaf46ddd76be99978f7` on 4 December 2026.
It contains each inspected file's byte length, test attributes, assertion macro
sites and selected fixture/helper/process call sites. These are lexical source
measurements, not executed test cases, dynamic fixtures or subprocess launches.

| Baseline source inventory | Files | Bytes | `#[test]` attributes |
| --- | ---: | ---: | ---: |
| Compiler integration | 20 | 222,906 | 198 |
| Data/runtime integration | 79 | 567,752 | 546 |
| Examples integration | 9 | 54,469 | 24 |
| Language integration | 83 | 473,283 | 583 |
| Tooling integration | 25 | 323,150 | 210 |
| Shared integration support | 1 | 5,602 | 0 |
| Dedicated files under `src/` | 45 | 684,333 | 428 |
| External fixtures | 45 | 12,922 | — |
| Python test files | 17 | 216,849 | — |

There are 217 integration Rust files and 2,331,495 bytes of dedicated Rust test
source in total. The baseline also records 501 test attributes embedded in 378
ordinary Rust implementation files. The 5,008,724 bytes for those files include
production implementation and must not be added to dedicated test source.
Dedicated files are recognized by `tests.rs`, `test.rs`, `*_tests.rs`,
`*_test.rs`, or a `tests` directory. Fixture counts include data and README
files below `tests/fixtures/`; embedded Flux string literals are represented by
helper call sites, not counted as individual executable fixtures.
Python test files must have a `test_*.py` or `*_test.py` name and contain an
authored `test_*` function or method. The `tools/test_census.py` command therefore
does not inflate the count of executable Python test modules.

The baseline examples manifest has 143 executable entries and three overwrite
rerun entries; there are 174 Flux example sources. At this revision, inspection
of the corpus loops gives `143 + 143*4 + 174 + 3*4 = 901` CLI invocations on a
successful exhaustive traversal. This is a source-derived workload estimate,
not process tracing. Changes to route selection must update their own workload
calculation; the immutable baseline is never an equality gate for future trees.

## Reproduce the source census

```sh
python3 -B tools/test_census.py source --revision b174e44 --output /tmp/baseline.json
python3 -B tools/test_census.py source --output /tmp/current.json
python3 -B -m unittest discover -s tools -p test_test_census.py
```

The revision mode reads Git objects and ignores local edits. The working-tree
mode includes unignored untracked additions and skips deleted tracked files.
The JSON explains the counting rules. Test attributes and assertion macros are
recognized outside Rust strings and comments. Custom assertion helpers are not
expanded. Helper definitions, loops, conditionals and input-dependent execution
mean static call-site counts cannot be reported as dynamic workload reductions.

## Measure execution costs

Run comparison measurements with the same toolchain, machine, build profile,
parallelism and environment, and retain the JSON receipts. `measure` records
the exact command, machine, complete combined output, exit status, wall time,
CPU time and Unix `wait4` peak RSS. Failed commands fail the census invocation
and retain diagnostics. Peak RSS means the largest individual child-process
resident set; it is not simultaneous aggregate memory of the process tree.

Receipts automatically record Git HEAD, working-tree dirty status, a SHA-256 of
the tracked diff against HEAD, and a digest/count of untracked implementation
and qualification source files. These identify local changes without embedding
their contents. The source snapshot is taken before the command; concurrent
edits should be avoided during comparisons. `--revision SHA` records a declared
revision and checks whether it matches HEAD when Git metadata is available. For
an archive without `.git`, it remains explicitly caller-declared and unverified.
`--toolchain TEXT` records the caller's toolchain identity. The receipt also
records selected build variables from the census runner's environment; an
`env` prefix in the supplied command may override them.

```sh
# Use a fresh, dedicated target directory to measure a cold test compilation.
# Record the machine/toolchain and do not mix this with warm execution time.
python3 -B tools/test_census.py measure --label cold-test-build \
  --toolchain "$(rustc +1.85.0 --version)" \
  --output /tmp/cold-build.json -- \
  env CARGO_TARGET_DIR=/tmp/flux-census-cold cargo +1.85.0 test --locked --all-targets --no-run

# Reuse the compiled target directory for startup-inclusive warm suite costs.
python3 -B tools/test_census.py measure --label warm-suite --samples 3 \
  --toolchain "$(rustc +1.85.0 --version)" \
  --output /tmp/warm-suite.json -- \
  env CARGO_TARGET_DIR=/tmp/flux-census-cold cargo +1.85.0 test --locked --all-targets

# Pass a compiled Rust integration test executable directly for per-test costs.
python3 -B tools/test_census.py measure --label individual-language --libtest \
  --output /tmp/individual-language.json -- target/debug/deps/language-HASH

# Trace launches separately: strace changes timings and requires ptrace support.
python3 -B tools/test_census.py measure --label traced-suite --trace-exec \
  --output /tmp/launches.json -- cargo +1.85.0 test --locked --all-targets
```

On Linux with a supporting strace, add `--trace-seccomp-bpf` alongside
`--trace-exec` to filter unrelated syscalls in the kernel and reduce tracing
overhead. The receipt records this opt-in mode; the default trace remains
portable. Both tracing modes still affect elapsed time and must be compared
separately from untraced execution measurements.

The cold target directory must be absent or empty at the start; the tool does
not delete build artifacts. `--libtest` discovers tests using stable libtest's
`--list --format terse` and invokes each with `--exact --nocapture`, serially.
Its individual times include test-binary startup; ignored tests remain ignored.
This mode is useful for identifying expensive families and does not reproduce
the parallel suite's elapsed time.

Trace receipts count successful `execve` calls by executable path, including
resumed calls and excluding failed PATH searches. Select the Flux executable
path when reporting Flux subprocess counts; Cargo, compiler, linker and test
binary executions are listed separately. `trace_valid` must be true before
using the counts. A sandboxed run in this Cloud environment refuses
`PTRACE_TRACEME`; tracing succeeds when the measurement command is run outside
that sandbox with the required permission. Run the census command itself with
`--trace-exec`, rather than wrapping it in a second tracer. A refused or partial
trace fails explicitly; its entries are not evidence of a complete subprocess
count. Untraced measurement remains available inside the sandbox.

## Sample aggregate process memory

On Linux, `--process-tree-memory` samples the command root and its current
descendants through `/proc`, without ptrace or additional dependencies. It adds
`process_tree_memory` to each command measurement and keeps the existing
`peak_rss_kib` wait4 statistic unchanged:

```sh
python3 -B tools/test_census.py measure --label warm-suite-memory \
  --process-tree-memory --memory-sample-interval 0.05 \
  --toolchain "$(rustc +1.85.0 --version)" \
  --output /tmp/warm-suite-memory.json -- \
  cargo +1.85.0 test --locked --all-targets
```

Compare baseline and candidate serially, with the same command, parallelism,
machine and sampling interval. The sampler builds a parent-PID graph from
`/proc/*/stat`, then sums `VmRSS` from the selected processes' status files. It
includes the command root (and strace if tracing is also enabled), excludes the
census sampler process, and counts processes rather than individual threads.

`sampled_max_aggregate_rss_kib` is the largest **sampled aggregate RSS**, not a
true peak or physical-memory total. Shared pages are counted in every process
that maps them. Process graph discovery and RSS reads are not atomic; allocation
spikes, short-lived children and exited/reparented processes may be missed.
Missing or unreadable stat/status entries are counted, and sampler errors are
reported. No observed root samples produce a null aggregate maximum, not a
zero-memory claim.

The receipt records `sample_attempts`, `samples_with_root`, the maximum observed
process count, the requested interval, total/longest scan wall time and sampler
thread CPU time. The interval defaults to 0.05 seconds and is the wait **after**
each scan; scan duration and scheduling increase the gap between observations.
This instrumentation adds overhead to command elapsed time, so compare it
separately from ordinary uninstrumented execution. `wait4` CPU times cover the
command tree; sampler thread CPU is recorded separately. The sampler stops and
joins before its result is consumed, including when waiting for the command
raises an exception.

## Reviewed consolidation candidates

The source baseline identifies the following candidates for assertion-level
review; none is authorization to delete a distinct contract:

| Baseline family | Potential replacement | Protected distinction |
| --- | --- | --- |
| `abstractio_ii` canonical/new duplicate | One shared-constructor fixture | Preserve source and expected output |
| General language fixture route loops | In-process semantic execution and a small interface matrix | Keep admission, host policy, route ownership and effect replay tests |
| Examples' exhaustive route/policy matrix | One production execution plus representative and extended matrices | Keep all manifest outputs, file effects and overwrite rejection |
| Documentary numerical minima | Check each discovered snippet and link | Keep real snippet execution and link validity |
| Comment spacing corpus assertion | Formatter/style ownership | Keep formatting idempotence and syntax preservation |
| Historical resource/transition families | Semantic resource and qualification suites | Keep memory ceilings, first faults, HIR/image verification and VM ownership |

Baseline mutation score, cold build time and dynamic subprocess count are not
inferred from source size. Measurement receipts and removed-assertion mappings
belong with each implementation tranche. A smaller source inventory alone does
not establish preserved regression detection or a faster workload.
