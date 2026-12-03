# Dimensio: batched mathematics as checked Flux

Use existing trailing rank cells for scalar, Optional or Result outputs.
For column means, move the column's sample axis to the back first:
`@:[1] stat.mean (arr.axes [2n 1n] samples)`. This avoids a new
mathematical qualifier and works for logical strided views.

The [source module](../../examples/mathematics/batched/batch.flx) covers:

| Operation | Contract over each real trailing matrix |
| --- | --- |
| `batch.inv A` | Square cells, with the original frame and square cell shape. |
| `batch.solve A B` | Equal frames, square A cells, and matrix right-hand sides B with the same row count as A. The result has B's shape. No frame broadcasting. |
| `batch.qr A` | For cells `[m n]`, stacked Q and R have trailing shapes `[m min(m,n)]` and `[min(m,n) n]`. |
| `batch.map_matrix S A F` | Any pure unary checked matrix callback `F` producing a dense Result with `linerr`. Shape `S` is explicit; a successful callback with a different shape gives typed `lin.badshape`. Pass a known numeric input before a reified overloaded callback, as in `batch.map_matrix [2n 2n] A &lin.inv` for an exact square batch. |

The module first forms logical matrix views, then uses Result traversal
rather than eager evaluation of every solver through rank map. A typed
failure or a mismatched declared output cell shape stops later solver
callbacks. Earlier fatal failures stay fatal. Stacking admits output
volume and verifies cell shape after the successful traversal; it does
not allocate a speculative result or sample an empty frame. Extracting
the boxed frame views and materializing output still cost work and
memory. These examples do not provide a fused or zero-allocation
batched kernel. Zero-width cells and empty frames are tested separately.

Reproduce the representative workloads with the existing checked CLI:

```sh
FLUX_REGISTRUM=0 FLUX_OPTIMIZE=0 flux profile examples/mathematics/batched/demo.flx
FLUX_REGISTRUM=0 FLUX_OPTIMIZE=1 flux profile examples/mathematics/batched/demo.flx
FLUX_REGISTRUM=0 FLUX_OPTIMIZE=0 flux profile benchmarks/dimensio/profile.flx
FLUX_REGISTRUM=0 FLUX_OPTIMIZE=1 flux profile benchmarks/dimensio/profile.flx
```

| Workflow | Storage policy | Logical work | Tracked peak bytes |
| --- | --- | ---: | ---: |
| Row/column means, determinants, exact inverse, solve, QR reconstruction | Generic | 987 | 7,246 |
| Same | Optimized | 987 | 5,592 |
| 64 two-by-two solves, inverses and QR reconstructions | Generic | 19,435 | 93,634 |
| Same | Optimized | 19,435 | 73,146 |

The batch profile verifies shape `[64 2 1]`, solution sum 256,
inverse shape `[64 2 2]`, and exact reconstruction on its selected
binary64 inputs. Measurements are observed on existing Linux checked
executables, with both policies producing the same output. These are
tracked reservations, not process memory or timings, and do not claim a
speedup or a rebuilt backend.
