# Ferrum 0.93.04: Inspect a pinned release without running it

`inspect_binary.py` reports the object format, architecture, sections,
and sized text symbols using local GNU or LLVM `objdump` and `nm`.
Text-symbol selection is by glob, ordered by declared byte size. It can
also disassemble a small, selected symbol. Large static symbols are not
necessarily hot at runtime; this is a way to choose inspection targets,
not a profile or throughput test.

## Use

Pass an artifact and its trusted `flux-ferrum-build-v1` build receipt,
the pinned source commit and binary SHA-256, and the corresponding
`Cargo.lock`. A receipt must identify a clean, locked Rust 1.85.0 release,
including its declared target, compiler details, Cargo version and flags.
The tool checks digest and revision consistency. It does not sign the
receipt or prove the compiler generated the submitted bytes.

```sh
python3 -B benchmarks/ferrum/inspect_binary.py "$release_binary" \
  --receipt "$trusted_receipt" --expect-revision "$release_revision" \
  --expect-sha256 "$release_sha256" --lock "$release_cargo_lock" \
  --match '*scalar_vm::*' --top 12 --output static-inspection.json

python3 -B benchmarks/ferrum/inspect_binary.py --check-report static-inspection.json
```

Add `--disassemble-at 0x...` using a sized symbol address from the first
report. Static link-time addresses are not live PIE/ASLR addresses. The
tool requires the entire symbol interval to lie in a recognized text
section. Ambiguous or oversized intervals are rejected; disassembly is
capped at 16 KiB of input code. Symbol aliases can share addresses; the
tool does not sum symbol lengths into claimed text coverage. An absent or
zero size is never estimated from adjacent symbols.

The program copies and hashes a bounded read-only snapshot before invoking
either tool. It does not execute the inspected binary. Tool calls time out
and accepted output is size-capped; this is not an operating-system quota
on transient tool output. Output files use exclusive creation. Missing tools, stripped symbols, and unsupported
formats are reported separately from measured data, never as zero-sized
code. A schema check validates shape and consistency only; it does not
revalidate a receipt or confer benchmark certification. Host performance
sampling is not part of this utility. A present `perf` stays
`not_collected`; an absent one is `unavailable`. Both have null samples.

## Verification evidence

The stock Linux x86-64 release for
`80b2439539091f4a196324a43df870fb51d79dff` was already built with locked
Rust 1.85.0. The snapshot matched binary SHA-256
`4fd09e38db7055fe757a7beed3c4f8814edf26a8508c47c24f3160456b2e2dea`.
GNU binutils 2.44 reported:

| Static observation | Verified value |
| --- | ---: |
| Artifact bytes | 22,097,672 |
| `.text` bytes | 13,837,968 |
| Sized text symbols | 22,124 |
| Text symbols without a reported positive size | 6 |
| Symbols matching `*scalar_vm::*` | 27 |
| `scalar_vm::Machine::execute` symbol size | 28,159 bytes |
| `scalar_vm::admit` bounded disassembly | 996-byte symbol |

The static and disassembly JSON reports passed the schema check. GNU was
exercised on this real artifact; LLVM-style headers were covered by a
fixture, not a macOS/Windows run. Perf was unavailable on the inspected
host. No instructions-retired, cache, timing, or runtime hotspot inference
is licensed by these observations.

## CI scope

The separate workflow is path filtered to Ferrum measurement files and its
shared Python helper and can also be run manually. It uses standard-library
`unittest` discovery with the workflow's checked-out source and verifies
schema/negative cases. It does not rebuild Rust, execute arbitrary release
artifacts, run optional linked phase probes, collect PMU data, or accept or
reject a PR based on throughput on a shared runner.
