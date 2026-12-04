# T.C.02: Inline scalar operands through shared kernels

The independently verified scalar image already has its one or two argument
values in an inline packet. The scalar arm now consumes that packet without
building an owned value vector. The normal HIR dispatcher still uses its
previous argument ABI for recursive/native execution. The two routes share
the same initial logical charge, registry arity, scalar kernels, checked
lifting, wide comparison work, and authored error conversion. No native,
packed, aggregate, effect, generic callback, or wide register-transfer
admission changed.

`vm_inline_scalar_calls` counts the verified VM sites that consumed an inline
packet after the normal initial charge; it does not count allocator calls
or represent the total cost of the script. `direct_value_buffers` still
counts existing owned-buffer sites. It no longer includes verified inline
scalar VM sites.

## Reproduce the structural check

Build both the exact published T.C.01 prerequisite and this candidate with
`--locked --release --features backend-audit --bin flux`. From the repository
root, generate the unchanged authored Machina VII targets:

```sh
cases=$(mktemp -d)
PYTHONPATH=benchmarks/qualification python3 -B - "$cases" <<'PY'
from pathlib import Path
import sys
from machina_vii import workloads

root = Path(sys.argv[1])
for name, source in workloads():
    if name in ["direct-scalar", "tail-recursion"]:
        (root / f"{name}.flx").write_text(source, encoding="ascii")
PY
# Set FLUX to the exact binary under observation.
for policy in 0 1; do
  for name in direct-scalar tail-recursion; do
    FLUX_OPTIMIZE=$policy "$FLUX" --backend vm "$cases/$name.flx"
    FLUX_OPTIMIZE=$policy FLUX_EXECUTION_METRICS=1 FLUX_MACHINA_METRICS=1 \
      FLUX_BACKEND_AUDIT="$cases/$name.$policy.audit" \
      FLUX_BACKEND_AUDIT_REFERENCE=strict \
      "$FLUX" --backend vm phases "$cases/$name.flx"
  done
done
```

Use a fresh output directory per binary. Require an authored exit of 0 and
empty stdout, an active strict sidecar with zero true reference entries and
refusals, identical logical work on both builds, and zero owned argument
buffers on these candidate paths. The inline site count must account for the
removed buffers; HIR remains a separate oracle on both policies. Release
timing/RSS traces must be separate from instrumented runs. Apply the
T.C.02 relative gates separately to each target, policy and session, and do
not replace the absolute VM/HIR gates with a relative improvement.

The focused Rust regressions compare every positive work cutoff on one
small mixed scalar program (compact and wide exact values, real square
root, Boolean operations, simple and structural equality), and compare
the authored origin of an exact-size failure before a right-operand
division failure. The existing scalar VM cancellation suite exercises the
same controlled checkpoints under the reference evaluator and the VM.
