# Fabrica 0.94.04: Linked layout and optional BOLT preflight

This audit is for Linux, using GNU `readelf`. It recognizes x86-64 and
AArch64 little-endian ELF executables and PIEs. It does not change Cargo
profiles, rewrite an executable or collect a timing or hardware profile.

## Audit a build

Use an existing complete [Fabrica build report](fabrica-receipt.md), or
provide a known binary digest independently:

```sh
python3 -B tools/fabrica_layout.py --report target/fabrica/report.json \
  --variant c --output fabrica-layout.json

python3 -B tools/fabrica_layout.py --binary ./flux \
  --expect-sha256 "$known_sha256" --require-structural

python3 -B -m unittest discover -s tools -p 'test_fabrica*.py'
```

The report path reuses the 0.94.03 matrix/PGO bridge and its portable-CPU
default. Its JSON is read from a non-symlink, bounded regular file,
and relative paths keep the original report directory. The digest-only path makes no inference about source, target flags
or build provenance. Both inspect a bounded private snapshot, after hashing
its bytes, without launching it. The output file, if specified, must not
already exist. Digest mismatch, malformed or unreadable ELF metadata and
unsupported tooling are refused. Time and accepted-output bounds are not
an operating-system sandbox for untrusted files. A successfully read artifact that does not
meet the structural gate is still reported; `--require-structural` then
returns exit status 2.

## Read the result

* **Linked layout:** recorded names, link-time addresses and byte sizes for
  allocated executable `.text`/`.text.*` sections. Named hot, cold,
  startup and exit subdivisions are identified if the linker kept them
  separate. No tags does not mean no cold functions: a linker can combine
  these input sections into one output `.text`. These names are not
  samples or evidence supporting an annotation or inlining change.
* **Conservative rewrite preflight:** requires a recognized ELF target, an
  executable entry lying in code, a `.text` section, retained static
  symbol-table section metadata, and nonempty REL/RELA sections targeting
  an executable text section and linked to a static symbol table. Ordinary
  `.rela.dyn` or `.rela.plt` are not a substitute. The audit checks
  section metadata, not every symbol, instruction or relocation entry.
  See [LLVM BOLT's supported inputs and relocation guidance](https://github.com/llvm/llvm-project/blob/main/bolt/README.md).
* **Optional tools:** discovery on PATH is separate from the structural
  gate. BOLT, perf2bolt and perf are not run or version-certified. A passing
  static gate is not BOLT compatibility, proof of a workload-matched
  profile, or semantic/performance certification. A still-experimental
  rewrite should use the exact linked artifact and matching independent
  profile, then separately pass correctness and held-out performance gates.

A GNU x86-64 fixture with explicitly retained code relocations and named
sections passes the structural gate. Plain and stripped fixtures and a
shared object do not. A tiny pinned Rust 1.85.0 executable linked with
`--emit-relocs` also passed, with `.rela.text` targeting `.text`; it was not
executed. On an existing 19,865,912-byte Flux ELF, GNU readelf
2.44 found 12,214,688 bytes in `.text` and a static symbol-table section,
but no qualifying static text relocation sections. This was a digest-only
inspection, not a measurement of a certified release. LLVM BOLT and perf
were not available on that host; no rewrite or speed result was obtained.

The path-filtered Fabrica workflow runs these receipt and GNU ELF fixture
tests on Linux x86-64. It compiles small C fixtures only; it does not rebuild
Flux, run BOLT or apply a timing gate. Ferrum's measurement-schema workflow
remains separate.
