# Factorisatio

`repeated.flx` uses each retained real solver with a vector and then a
strided matrix of right-hand sides. Its tests check the independent expected
solutions and compare LU and QR with the existing one-shot operations.

To compare repeated real LU solves with the same matrix and output:

```sh
python3 -B benchmarks/factorisatio.py target/release/flux
```

The profile records logical work and tracked peak memory under both
optimization policies, not throughput or total process memory. The reusable
path factors once and applies the result to eight independent right-hand
sides; the reference repeats `lin.solve A B` eight times. If all right-hand
sides are already available together, a single matrix RHS for `lin.solve`
also avoids repeated factorization without retaining a reusable solver.
