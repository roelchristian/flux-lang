# Signatura: user callable descriptors

This small non-timing control isolates repeated construction from
representation sizes. Compare a Memoria II Mensura binary to a Signatura
binary, built with the same Rust toolchain and target. Save this fixture as
`closures.flx`:

```flux
factory(bias:z):z -> z := \x -> + x bias
functions := @: factory (.. 1z 2000z)
call(f:z -> z):z := @ f 1z
total := +/ (@: call functions)
! =>
    ? =>
        = total 2003000z : 0n
        _ : 1n
```

For each binary:

```sh
FLUX_OPTIMIZE=0 flux run-hir closures.flx
FLUX_OPTIMIZE=0 flux profile closures.flx
FLUX_OPTIMIZE=0 FLUX_EXECUTION_METRICS=1 flux phases closures.flx
```

The first command checks the independently determined sum and produces no
output. The other two measure layout and execution boundaries separately.

| x86-64 Linux, Rust 1.85 | Before | Signatura |
| --- | ---: | ---: |
| Inline `Function` size | 104 B | 72 B |
| Inline `Fun` size | 168 B | 136 B |
| Inline `V` size | 48 B | 48 B |
| User callable builds | 2,002 | 2,002 |
| Shared callable instance copies | 6,000 | 6,000 |
| Logical work units | 24,020 | 24,020 |
| Tracked peak bytes | 990,128 | 990,128 |

The 2,002 builds now share the descriptors for the two named functions and
the single lambda. The same number of runtime value shells are created or
copied, but a user shell no longer clones its formal list or its declared
signature. A shape contract was already internally shared; the user shell
and its pending return no longer hold separate contract pointers. The
measured inline size changes do not imply the same reduction in total heap
or process memory. The tracked ledger does not count the erased structural
metadata copies, and the numbers above are not a throughput benchmark.
