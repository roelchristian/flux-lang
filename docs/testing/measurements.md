# Initial consolidation measurements

Collected on 4 December 2026, Linux x86-64, Rust 1.85.0, debug profile.
Baseline: an untouched `git archive` of
`b174e44e76b60b4f2216bdaf46ddd76be99978f7` in `/tmp/flux-baseline`.
Candidate: the implementation working tree before integration of PR #350's
benchmark/fixture reorganisation (`8e0c4c0`). These samples remain historical
comparisons against `b174e44`, rather than measurements of the later merged
candidate. Compact receipts,
commands, source hashes where available, output hashes and individual examples
timings are in [measurements.json](measurements.json). Full local command logs
are retained at the receipt paths recorded there.
Those raw receipts are temporary session artifacts; the compact record is the
repository artifact and is not a release qualification receipt.

| Measure | Baseline | Candidate | Interpretation |
| --- | ---: | ---: | --- |
| Integration Rust files | 217 | 209 | Eight fewer files |
| Additional dedicated Rust files under `src/` | 45 | 45 | Unchanged |
| Dedicated Rust test source bytes | 2,331,495 | 2,338,298 | **6,803 more bytes** (0.29%) |
| Integration `#[test]` attributes | 1,561 | 1,563 | Corpus split and interface witness outweigh one removed duplicate function |
| Integration assertion macro sites | 3,301 | 3,302 | Static count; helpers and parameter cases are not expanded |
| Actual Flux launches, ordinary all-target suite | 12,187 | 10,105 | **17.1% fewer**, successful `execve` counts |
| Isolated warm all-target execution | 85.472 s | 71.291 s | **16.6% lower** in these single samples |
| Largest individual-process RSS, warm suite | 64,880 KiB | 64,936 KiB | Essentially unchanged; **not** aggregate tree memory |
| Ordinary corpus Flux launches, calculated | 901 | 184 | 79.6% fewer; excludes other examples-target modules |

All warm comparison commands used precompiled binaries, completed successfully
and performed no Flux compilation. No other task build or suite ran concurrently
with the isolated samples. The candidate ordinary run passed 2,452 tests, with
two ignored tests: the pre-existing ignored unit test and the new explicitly
scheduled exhaustive examples test. The latter is also executed separately
during validation.

The source count is deliberately not presented as progress toward the byte
target. The new interface matrix, explicit policy and stack handling, and corpus
qualification harness add source. Nor do the global process and warm-time
results reach the proposed 50–70% and 30–50% reduction targets. The unchanged data
target took about 30.5 seconds of the candidate's warm run, making its remaining
semantic, resource and policy matrices important subjects for careful review.
This evidence does not authorize removing their distinct contracts.

## Measurement limits

These are exploratory samples on one shared Cloud machine, without frequency
control, statistical confidence intervals or a cross-platform comparison. They
are not release performance gates. Tracing was run separately outside the
ptrace-restricted sandbox. The baseline used ordinary `strace`; the candidate
used its Linux seccomp filter to reduce tracing overhead. Both traces were
complete and successful. Their wall times are not compared.

The baseline's initial empty-target compilation reported 147 seconds in Cargo
output; its cold-build peak RSS was not captured. The candidate's fresh-target
measurement recorded 197.365 seconds, but overlapped baseline tracing and active
editing. That receipt is retained as build-validation evidence, **not** a valid
compile-speed comparison. A controlled cold-build pair remains outstanding.
Whole-tree simultaneous memory measurement also remains outstanding.

The examples-only individual profile runs each named test serially in a fresh
test process, including startup. The former monolithic corpus took 23.203 seconds;
the candidate ordinary execution test took 5.519 seconds and its separate
formatting test 0.680 seconds. These serial profiles are distinct from the
parallel all-target measurements. They do not profile every Rust test. The
ignored exhaustive test remains ignored in this individual timing mode; its
successful execution belongs to separate qualification validation.

An earlier candidate validation exposed a real stack-size difference between
libtest workers and the CLI. The retained deep-application witness now passes on
an explicit scoped 8 MiB worker; [Instrumentum](instrumentum.md) documents that
choice and its overhead. Failed, rebuilding and briefly overlapping trial runs
are excluded from the warm comparison.

See [census.md](census.md) for commands to repeat source, launch, cold/warm and
individual measurements. Each future tranche should add measured costs and an
assertion map, rather than extrapolating these results to unreviewed families.

## Validation

The measured, pre-integration working tree passed:

- `cargo fmt --all -- --check` and `git diff --check`.
- `cargo test --locked --all-targets`: 2,452 passed, two ignored as described above.
- The exact ignored exhaustive examples test: one passed.
- `FLUX_OPTIMIZE=0 cargo test --locked --test compiler --test language`:
  198 compiler and 583 language tests passed.
- Clippy with `-D warnings`, all targets, both default and `backend-audit` features.
- `backend-audit` tooling tests: 23 passed.
- The injected-reference bridge unit test under `backend-audit`: one passed.
- Python tooling discovery: 59 passed, including all 11 census tests.
- Workflow YAML and embedded Bash syntax, and programme-document links.

Cargo checks used Rust 1.85.0 and the locked dependencies; after dependency
fetching they ran offline. The qualification receipt preserves its commands and
result summaries. Hosted workflows, release builds, expanded release oracles,
controlled performance qualification and platform runners were not executed in
this local session. Their existing CI requirements remain in effect.
