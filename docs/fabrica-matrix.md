# Fabrica 0.94.01: controlled release build matrix

This is build instrumentation, not a release-profile change or a speed claim.
Python 3.11+, a clean Git checkout, and Cargo and Rust **1.85.0** are required.
The default selects the pinned installed toolchain via rustup. Use
`--toolchain-bin /path/to/bin` for an unpacked pinned toolchain.

```sh
python3 -B tools/fabrica.py --dry-run --output target/fabrica-plan
python3 -B tools/fabrica.py --output target/fabrica-x86-generic
python3 -B tools/fabrica.py --cpu x86-64-v3 --variant c --output target/fabrica-v3-c
python3 -B -m unittest discover -s tools -p test_fabrica.py
```

The default matrix builds Control and A–G in separate fresh Cargo target
directories, under the existing Cargo `release` profile. Profile overrides
apply only to the experiment's Cargo processes. Control and A use Cargo's
`lto = false` behavior, not its explicit `"off"` behavior; local LTO may
still apply. The exact opt level, LTO, and codegen units for every variant are
visible in a dry run. Default Cargo release/debug/test workflows are unchanged.

`--cpu portable` selects generic CPU code generation for the chosen x86-64
or AArch64 target. `x86-64-v3` is optional on x86-64. `native` is host-specific
and only valid when the target matches the Rust host. Those optional binaries
are not general-distribution candidates. A cross-target experiment requires
the pinned target's Rust standard library and an explicit `--linker`. Use a
linker driver that supports `--version`. Without a cross target the default
driver is `cc`. The driver records the linker and supported target features as
reported by the tools. It does not claim the resulting binary was tested
on other CPUs or operating systems.

`--output` must not exist. Put it outside the source tree or inside an ignored
location such as `target/`. `--dry-run` writes nothing, even if a cross target's
standard library isn't yet installed. Actual builds require it. By default,
the driver sets one Cargo job, `--locked`, no incremental compilation,
unwinding panics, and the same explicit non-treatment profile settings across
variants. `--offline` additionally disables Cargo network access. Use
`--cargo-home` to select a dependency cache or vendored source configuration.
Cargo config containing settings other than registry sources and network
policy is rejected, as are unsupported release controls such as per-package
profile overrides in `Cargo.toml`. Source and configuration are checked before
and after each successful build. Ordinary ambient Cargo profile, compiler
wrapper, and Rust flags are not passed through. The declared environment is
included in the report;
inspect host paths before sharing it.

Each build saves separate Cargo stdout/stderr and updates an atomic
`report.json`. It records Git revision and tree, manifest and lock hashes,
Cargo/Rust/LLVM/linker versions and executable tool hashes, target and
features, exact commands and profile flags, build wall time, and executable
hash and byte size. The source commit time is forwarded as
`SOURCE_DATE_EPOCH` for tools that honor it.
On Linux, peak RSS is the kernel's `wait4` maximum for the Cargo child
and its reaped descendant processes. It is **not** the sum of RSS
for simultaneously live compiler processes. Other platforms report it as
unavailable rather than fabricate a measurement. Fresh variant build dirs
do not imply a cleared dependency cache, filesystem cache, or uniform
machine load.

An interrupted or failed build stops the matrix and preserves logs, with
later variants left planned. A selected subset cannot mark the full matrix
built. A successful build is not evidence of language parity or a performance
win. To compare artifacts with Ferrum, use the successful manifests' exact
binary paths and hashes and run the independent correctness and benchmark
gates separately. This first driver neither changes the release profile nor
runs PGO or generates release certification.
