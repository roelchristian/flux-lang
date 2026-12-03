# Ferrum 0.95.03: one checked literal / Finish experiment

The preceding [opcode-pair census](OPCODE_PAIRS.md) observed
`Constant → Finish` at the same authored leaf on arithmetic, recursion and
short-circuit workloads. This checkpoint asks only whether that pair can take
one dispatcher-loop trip in a test build without changing the observed
language contract. It does not add an executable opcode, rewrite instructions,
change the production binary's opcode loop, or measure throughput.

## Narrow proof

1. Registrum already admitted the immutable executable image against checked
   HIR. The extra local proof requires two adjacent PCs inside the same
   function, a literal producer followed by `Finish`, one authored source
   identifier and the same register. It declines anything else. There is no
   speculative work or mid-site replay.
2. The regular `Enter` still executes **before** the literal. Its cancellation
   poll, logical debit, depth check and register-window admission stay exactly
   where they were. No constant is decoded or admitted early.
3. The original literal evaluation and register write must both succeed. Only
   then is the next loop dispatch omitted and the original `end_value` path
   called. That path still exits the scope, guards the actual exact value,
   checks the register's contract and reclaims eligible frames. It uses the
   original `Finish` provenance. `Finish` has no separate work debit or
   cancellation poll to move, add or suppress.
4. The image retains both instructions and all addresses. Branches, native or
   user calls, captures, structural operations and effect transfers are not
   collapsed. The virtual instruction count and opcode-pair trace retain
   both attempted dispatches when the producer succeeds, even if `Finish`
   fails. A producer failure never attempts the second step.

The separate attempted/completed count records omitted dispatcher-loop trips,
not eliminated virtual operations, physical CPU instructions or measured time.
It never changes the resource ledger or any public metric.

## Reproduction

Using the locked Rust 1.85.0 toolchain:

```sh
cargo test --locked --lib leaf_ -- --nocapture
```

The proof rejects mismatched registers or provenance and wrong opcode, owner or PC inputs
without executing them. Runtime tests compare the unmodified VM, the
experiment and HIR under both optimization policies. They compare exact
structured errors and output across every work cutoff and every deterministic
cancellation poll through one finite workload. The test distinguishes the
excessive typed literal `256z` (producer failure) from `256` (inline producer
succeeds; the original Finish rejects it at an eight-bit exact limit), and
checks that a guard can leave the latter untaken. Separate accounting proves
successful dispatch-loop avoidance and identical ordinary telemetry.
The emitted `leaf-trial-v1` row gives optimization policy, logical work,
virtual dispatches, omitted Finish attempts and successful Finishes.
The `leaf-trial-polls-v1` row gives optimization policy and the first
countdown at which the controlled run succeeds.

This is not a threshold, an instruction-selection policy, a general proof of
fusibility, or evidence of faster execution. A future production decision
would require broader workloads, any independently checked encoding under
consideration, and uninstrumented comparative timings.

### Observed fixture

On Rust 1.85.0 x86-64 Linux, both optimization policies gave the same
`poly 7z` observations: 26 logical work units, 22 virtual instructions, one
omitted Finish dispatcher trip and one completed Finish. Work cutoffs 1–25
agreed on failure; 26 succeeded. Under controlled execution, countdowns 0–49
agreed on cancellation, exact provenance and prior output; 50 was the first
success. The whole test-only opcode-pair report matched the unchanged VM.
These are observations of this fixture, not speed or memory improvements.
