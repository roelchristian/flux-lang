# Initium II (0.101.04): aggregate startup ownership

The ordinary backend is still HIR. An explicit VM run must have independently
verified startup **and** entry ownership; a verified eager value cannot turn a
reference action root into a VM-owned program.

The existing scalar Full image retains priority. Otherwise an Island image
may contribute dedicated, zero-arity initializer owners. A cached Unitas
startup plan ties the complete ordered set to the admitted HIR's lexical
identity, root slots, source definitions and executable functions before
opening a runtime ledger. An incomplete Island set is not used even as an
ordinary HIR-to-VM island. Callable shells preserve their existing early/SCC
schedule. Only success publishes a prepared slot.

The admitted eager subset is closed literal, lexical read, sequence, record
and tuple construction, checked scalar operations, and two post-operand native
constructors: `form` with natural dimensions and matching primitive sequence
cells, and `#:` over matching closed primitive columns. Reuse Constructio
builders and the ordinary checked native kernels. Dynamic dimensions, cell
counts and column lengths are checked by the same kernels at execution, not
by inspecting values during admission. Range-producing `form` and rows/table
round-trip rewrites do not enter this cohort, nor do arbitrary native calls,
deferred stream/query demand, unresolved evidence, or unproved application.

An exact closure/reification or a suspended block can be constructed as
data. Its authored body, captures and value identity are preserved; acquiring
the value does not execute the body, force an action or confer ownership on
a later caller. The startup owner is not a callable transfer target. A fault
does not publish the unfinished value or retry the binding in HIR. Logical
work and cancellation use the existing staged checkpoints. The VM's register
and builder storage is tracked; physical memory usage need not be identical
to the reference evaluator.

The [Probatio V query witness](nucleus_ii/ready-in-query.flx) attributes
21 recursive entries to three eager bindings at its reviewed baseline:
5 for the table and 9 plus 7 for the two dense arrays. These are the startup
sites this change owns in Preview: both optimisation policies publish all
three eager bindings, consume 163 work units, and produce the original
stdout. The current schema-2 strict audit records 16 actual
`Eval::eval` entries and 16 HIR dispatches in the remaining mixed root;
startup itself refuses reference entry even in builds without the audit.
The reduced query similarly goes from 28 historical recursive entries
to 8 live ones with three verified eager publications and 150 work
units. The recorded baseline is not redefined by these live checks.
Explicit VM still refuses either root before running the verified startup.
Root construction and forcing remain separate qualification work.

Preview image and native-array counters include the new startup entries.
The shaped-call, nested query and numerical continuation witnesses now
account for those entries separately from owned callbacks or a packed
commit. For the staged opaque case, the startup image only constructs the
suspension; one reference root still forces the producer and no VM packed
commit or replay occurs. The opcode profiler's unowned control concatenates
two sequences at startup: no initializer is published through the VM,
no VM instruction is profiled, and eleven HIR fallback dispatches are
observed under each optimisation policy. Published historical opcode data
is not regenerated.

Reproduce the local focused checks with:

```sh
cargo test --locked --features backend-audit --lib initium
cargo test --locked --features backend-audit --test tooling electio
cargo test --locked --features backend-audit --test tooling probatio_reference
cargo build --locked --features backend-audit --bin flux
python3 -B benchmarks/probatio_v.py target/debug/flux --profile post-initium
python3 -B tools/transitus_census.py
```
