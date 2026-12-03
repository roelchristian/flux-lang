# Fabrica 0.94.03: benchmark receipt bridge

The Fabrica matrix and PGO runners produce their own experimental
`report.json`. Ferrum Mensura 0.93.01 takes a
`flux-ferrum-build-v1` receipt. Convert a complete report as follows:

```sh
python3 -B tools/fabrica_receipt.py target/fabrica/report.json \
  --variant c --output fabrica-c.build.json
python3 -B tools/fabrica_receipt.py target/fabrica-pgo/report.json \
  --output fabrica-pgo.build.json
python3 -B -m unittest discover -s tools -p test_fabrica_receipt.py
```

The receipt is bound to the current executable bytes, not just the filename.
Use `--binary` if the executable was copied without changing it. The PGO
report directory must still contain its merged and raw profile files. The
converter verifies the locked-build command, exact source and lock hashes
reported by Fabrica, pinned Rust/Cargo identity, LLVM version, Cargo profile
settings, CPU policy, and artifact hash. It refuses partial matrices,
unfinished PGO reports, missing artifacts, and altered profile bytes.
Only explicit `--allow-host-specific` accepts native or x86-64-v3 reports;
those receipts are still marked non-portable.

The bridge records the exact underlying Cargo `release` profile in
`cargo_profile` and `profile_settings`. The Mensura gate receives the
deliberately ineligible `profile: "fabrica-experimental"` so these receipts
can be used for correctness checks or exploratory comparisons without
qualifying for `--require-certified`. The bridge itself also rejects
`--require-certified`: build completeness and artifact custody are not
independent performance or release certification. No production build
settings change.
