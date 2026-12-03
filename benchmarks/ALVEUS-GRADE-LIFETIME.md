# 0.97.05 Alveus: retire completed grade keys before result admission

`arr.grade` now releases its temporary vector of keys after the checked
stable permutation returns, including its final cancellation checkpoint,
and before admitting the one-based result. Reconstruction uses only the
owned permutation. The selector sequence, comparison admission, sort
work and cancellation sites are unchanged. There is no pool, retained
capacity, credit, replay, or new memory-accounting route. This permits
more executions within a physical memory cap; it does not relax any
earlier allocation, type or runtime failure.

Linux x86-64, Rust 1.85.0, unchanged locked dependencies, same dev profile
without debug information. The historical comparison below used draft
`bbef61a` (#277, tree `da044cb5`) and its local early-drop result
(tree `d50ef96a`). This standalone change applies the same key release
directly to main's original grade loop; it does not depend on #277.
Both optimization settings gave the same observations. Peaks describe
tracked live reservation bytes, not RSS or time.

| Grade of 1,024 rows | Tracked peak before | Tracked peak after | Logical work (same) | Cumulative tracked bytes (same) |
| --- | ---: | ---: | ---: | ---: |
| Ascending, inline integer keys | 131,512 | 90,552 | 13,339 | 172,704 |
| Descending, wide integer keys | 254,392 | 221,624 | 39,963 | 664,224 |

All four before/after-policy pairs emitted identical output and finished
with 41,360 tracked live bytes. In both workloads the candidate succeeded
at exactly its measured peak and failed a byte below it, with the same
grade span as the baseline. The baseline still failed at the candidate
peak and only succeeded at its own higher peak. The lower peak therefore
does not come from skipping charges: fewer dead keys overlap the result.
For descending keys, the permutation's two scratch buffers still set
the earlier, unavoidable high-water point. The fixed-cap regression is confined to Linux x86-64 and allows a margin
for small interpreter changes; the selector-attribution test is portable.

```sh
for policy in 0 1; do
    for fixture in grade-inline grade-wide; do
        script="benchmarks/alveus/$fixture.flx"
        FLUX_OPTIMIZE=$policy /path/to/before/flux profile "$script"
        FLUX_OPTIMIZE=$policy /path/to/after/flux profile "$script"
    done
done
cargo test --locked --test data grade_
```
