# Mensura V (0.99.05): checked shape returns

With the existing Registrum opt-in, the register VM can execute saturated
direct calls to an independently admitted closed named declaration with a
shape contract. The call descriptor binds the authored source, exact callee
and body, and presence of a result guard. The image verifier independently
checks these alongside the typed argument windows, destination and resume.

The shared checked application machinery still performs input shape admission
after argument evaluation. A result guard belongs to the current VM return
depth. Tail transfers retain pending guards; a non-tail callee returns through
its own suffix. Pending guards finish from innermost to outermost before
result publication, preserving work, cancellation, and the original
diagnostic locations. A failed guard cannot re-enter the HIR evaluator.

The checked HIR backend remains the default. The fixture starts through
ordinary HIR host orchestration and still uses native layout and arithmetic
kernels; the claimed execution boundary is the opted-in named call island.
Indirect shaped calls, higher-order and contextual shape instantiations,
and shape-qualified action results remain on their existing routes.

```sh
cargo test --locked --lib mensura_v
python3 -B tools/transitus_census.py
python3 -B -m unittest discover -s tools -p test_transitus_census.py
```

The focused tests require active VM shape-call and successful return
witnesses, reject recursive HIR entry while those bodies execute, check
authored failure spans and partial output, sweep logical-work and
cancellation boundaries, and independently reject forged callee, guard
and return descriptors.
