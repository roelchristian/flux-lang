# Pondus 0.96.01: execution-local print staging

Flux already gives the evaluator and its native kernels one execution-owned
work account. This checkpoint does not add another account, public budget API,
reservation scheme, or a change to cancellation frequency.

The private script-line printer captures the existing account once on entry
instead of resolving it through thread-local state for each charged visit,
output quantum, or record key. The printer performs no host or Flux callbacks.
The account alias is dropped with the printer before any staged line can be
published to the writer. The returned staged bytes retain only their existing
tracked memory lease. A writer that reenters Flux installs a separate run's
existing ledger and restores the outer one on return.

Every charge remains at its existing site: node polling precedes visit work,
the byte cap precedes byte work, and byte work precedes output allocation.
The original host grant checks and write/flush polls surround publication.
A failed allowance is not prepaid, rounded into fewer charges, or moved
ahead of a prior diagnostic. The occasional one-off ambient operations
outside this staging printer and all memory and wire-byte reservations are
unchanged.

Run the focused boundary regressions with Rust 1.85:

    cargo test --locked --offline --lib pondus_

This deliberately does not implement independent regional budget acquisition,
parametric precharging, superinstruction accounting, or cancellation
countdowns. It is independent of the VM cutover and of Impulsus. The expected
reduction here is structural (one lookup per staging printer, rather than one
per charged staging step), not a measured throughput claim.
