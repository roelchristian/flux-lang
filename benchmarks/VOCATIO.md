# Vocatio III: checked calls from a register window

Build the current tree with `cargo build --locked --bin flux`, then compare
the reference evaluator and the experimental VM using the same executable:

```sh
for optimize in 0 1; do
    for vm in 0 1; do
        FLUX_OPTIMIZE=$optimize FLUX_REGISTRUM=$vm \
        FLUX_EXECUTION_METRICS=1 FLUX_MACHINA_METRICS=1 \
        target/debug/flux phases benchmarks/vocatio.flx
    done
done
```

The witness is three lines: `21`, `42`, `55`. The fixture uses one
three-argument direct call with independently computed operands, selects
a callable at runtime, constructs two partials, and invokes them in
tail and non-tail positions.

In the VM run, `vm_register_calls` identifies the wide direct transfer
without a transient argument vector; `vm_indirect_calls`,
`vm_partial_calls` and `vm_tail_transfers` check the other paths.
`direct_value_buffers` counts argument-buffer sites, not allocator
operations or bytes. Native scalar primitives still take their existing
owned arguments; partials still own a tracked backing. In particular,
`partial_backings` records retained prefix allocation, not saturation.
The same checked source order and logical work must hold in both runs.
This is a structural result, not a throughput claim.
