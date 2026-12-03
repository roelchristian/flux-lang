# Testimonium: checked witness measurements

Compare a binary built from the 0.92.02 Signatura source with one built
from the 0.92.03 candidate. Keep the same toolchain, profile and machine.
For example, direct the unchanged [Machina benchmark](MACHINA_VII.md) at
each binary:

```sh
python3 benchmarks/machina_vii.py /path/to/signatura/flux --runs 1 > before.json
python3 benchmarks/machina_vii.py /path/to/testimonium/flux --runs 1 > after.json
```

Use `counters` from each matching source/policy row. On Rust 1.85, Linux
x86-64, two debug binaries with debugging information disabled gave the
same event counts under both execution policies:

| Workload (8,000 items) | Before | After |
| --- | ---: | ---: |
| Direct scalar: type queries | 40,006 | 24,005 |
| Direct scalar: logical work | 216,016 | 216,016 |
| Polymorphic callback: type queries | 8,011 | 8,011 |
| Polymorphic callback: logical work | 24,019 | 24,019 |
| Polymorphic callback: cumulative tracked bytes | 7,681,572 | 3,105,540 |
| Polymorphic callback: peak tracked bytes | 770,436 | 769,832 |

The direct-scalar workload recorded 16,001 closed fitter skips. All
8,000 repeated polymorphic callback frames used compact evidence, with
one frame on the program's surrounding structural path. Lexical frame
layout fell from 104 to 96 bytes (8-byte alignment) on this target;
`flux profile` still reports the structural evidence backing layout as
216 bytes. The layout numbers do not include external objects or
allocator overhead.

Cumulative ledger admissions are not process allocation counts or live
memory. The callback workload reduced repeated evidence allocation; it
did not eliminate lexical type queries or demonstrate a throughput gain.
For direct scalar, captured callback, and polymorphic callback, verified
stdout, stderr and process status were equal at one unit of fuel and at
one unit below, at, and one unit above the measured workload charge,
under both execution policies.
