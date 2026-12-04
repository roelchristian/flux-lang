# Static inspection of a pinned release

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
python3 -B benchmarks/harness/inspect_binary.py "$release_binary" \
  --receipt "$trusted_receipt" --expect-revision "$release_revision" \
  --expect-sha256 "$release_sha256" --lock "$release_cargo_lock" \
  --match '*scalar_vm::*' --top 12 --output static-inspection.json

python3 -B benchmarks/harness/inspect_binary.py --check-report static-inspection.json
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

## CI scope

The separate workflow is path filtered to the maintained benchmark entry point,
manifest, shared measurement files and workflows and can also be run manually. It uses standard-library
`unittest` discovery with the workflow's checked-out source and verifies
schema/negative cases. It does not rebuild Rust, execute arbitrary release
artifacts, run optional linked phase probes, collect PMU data, or accept or
reject a PR based on throughput on a shared runner.
