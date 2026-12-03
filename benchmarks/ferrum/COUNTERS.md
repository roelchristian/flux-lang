# 0.93.02: optional Linux perf counters

Ferrum can attach a separate hardware observation to an ordinary run. It
does not replace the existing timing/semantic comparison or require a
modified interpreter. The tool uses only Python's standard library.

```sh
python3 -B benchmarks/ferrum/counters.py --probe
python3 -B benchmarks/ferrum/counters.py -- target/release/flux run-hir workload.flx
python3 -B -m unittest discover -s benchmarks/ferrum -p test_counters.py
```

A program with a nonzero expected exit status can supply
`--expected-status`. The runner integration can call
`measure(execution.command(), cwd=execution.cwd, env=execution.environment,
timeout_s=execution.timeout_s, expected_stdout=case.expected)`. The caller
should independently verify semantics before comparing benchmark builds.
The optional profiler checks each wrapper run against the uninstrumented
execution's exact stdout, stderr and exit status. It never presents a
timing pass as a hardware observation. Rerun only deterministic, safe
workloads: the process is independently launched for each supported pass.

## Measurements and degraded operation

- **Uninstrumented:** one monotonic elapsed-time observation. On Linux,
  peak RSS is the specific child reaped by `wait4`, recorded as KiB with
  source `linux_wait4_ru_maxrss`. There is no GNU time estimate or
  cumulative `RUSAGE_CHILDREN` substitution. Without the Linux API the
  portable timed run reports no RSS. Tracked Flux memory and process RSS
  answer different questions.
- **Hardware:** cycles/instructions and branches/branch misses run as two
  independent small grouped passes with user-mode modifiers. L1 data,
  LLC, L1 instruction and dTLB events run separately. Page faults and
  context switches share a separate software pass. No global `perf stat`
  recording, package installation, privilege adjustment or sysctl change
  takes place. Both wrapper and non-wrapper executions use the same
  `LC_ALL=C`, working directory, supplied environment, and argv.
- **Unavailable is not zero.** The result retains a reason for missing
  perf, unsupported events, denial, invalid/missing rows, timeouts and
  outcome mismatches. Multiplexed or ambiguous hybrid rows cannot supply
  counts or derived ratios. If only software events are permitted, a
  controlled software probe can enable that pass without retrying the
  workload under hardware counters. Partial coverage retains the reported
  raw count for diagnosis but has no usable value.
- **Derived measures:** IPC and branch miss fraction require two usable
  observations in the same named group, positive divisor, and the same
  reported event-runtime measurement. A usable observation has positive
  runtime and 100% running coverage at perf's reported precision.
  `--no-scale` prevents extrapolating counts. Independently timed or
  grouped runs are not interchangeable; a process execution covers
  startup, compilation and rendering unless another supported phase
  harness explicitly isolates the workload.

The input format follows the upstream [perf stat manual](https://man7.org/linux/man-pages/man1/perf-stat.1.html)
(noninterval semicolon-separated output). See [Linux perf security](https://docs.kernel.org/admin-guide/perf-security.html)
for permission semantics. Receipt eligibility and controlled-host performance
certification remain separate from these raw observations.
