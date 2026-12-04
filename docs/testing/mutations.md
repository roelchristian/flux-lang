# Selected regression sensitivity checks

These are isolated witness perturbations, not a formal mutation score. They show
that selected surviving assertions reject altered observations. They do not
establish equivalence of the complete old and new suites, and no production
implementation was mutated.

## Dense statistics representation law

Performed on 4 December 2026 with the debug CLI built from baseline
`b174e44e76b60b4f2216bdaf46ddd76be99978f7`. Only a temporary copy of the fixture
source changed; the checkout and shared fixture files were untouched.

Control: `statistics::dense_layouts::dense_statistics_read_contiguous_offset_and_strided_values_without_flattening`.
The fourth logical diagonal value is `3r`; off-diagonal cells contain the sentinel
`99r`. The mutant replaces the final `3r` in the diagonal array with `99r`,
simulating contamination of the logical view by a sentinel value. The independent
contiguous reference and offset view remain unchanged.

```diff
-strided := arr.diag (form [4n 4n] [4r 99r 99r 99r 99r 1r 99r 99r 99r 99r 4r 99r 99r 99r 99r 3r])
+strided := arr.diag (form [4n 4n] [4r 99r 99r 99r 99r 1r 99r 99r 99r 99r 4r 99r 99r 99r 99r 99r])
```

Both fixtures run successfully with empty stderr. In all four combinations of
default/`run-hir` and optimized/generic execution, the control matches the retained
expected stdout, whereas the mutant differs:

| Observation | Control | Mutant |
| --- | --- | --- |
| Independently expected contiguous summary | Matches | Matches |
| Offset and strided summary equality | `(1b, 1b)` | `(1b, 0b)` |
| Covariance and weighted mean | `(?1 1.5, ?1 4)` | `(?1 1.5, ?1 4)` |
| Complete retained expected-output assertion | Pass | Reject |

The covariance happens to remain unchanged for this perturbation. The explicit
representation law therefore detects a difference that those two trailing
numeric expectations alone would miss.

Reproduce from the repository root after `cargo build --locked`:

```sh
python3 - <<'PY'
import os
from pathlib import Path
import re
import subprocess
import tempfile

binary = Path("target/debug/flux").resolve()
test = Path("tests/data/statistics.rs").read_text().split(
    "fn dense_statistics_read_contiguous_offset_and_strided_values_without_flattening()", 1
)[1]
source = re.search(r'r#"(.*?)"#', test, re.S)[1]
old = "strided := arr.diag (form [4n 4n] [4r 99r 99r 99r 99r 1r 99r 99r 99r 99r 4r 99r 99r 99r 99r 3r])"
assert source.count(old) == 1
mutant = source.replace(old, old.replace("99r 3r])", "99r 99r])"))
expected = (
    "(?1 3, ?1 1.5, ?1 3.5, [7/2 1 7/2 2], [1 1 3], "
    "[?0 ?1 4 ?1 1 ?1 4], [-3 3 -1])\n(1b, 1b)\n(?1 1.5, ?1 4)\n"
)
env = {key: value for key, value in os.environ.items() if not key.startswith("FLUX_")}
with tempfile.TemporaryDirectory(prefix="flux-statistics-mutation-") as directory:
    path = Path(directory) / "main.flx"
    for case, fixture in [("control", source), ("mutant", mutant)]:
        path.write_text(fixture)
        for mode in [[], ["run-hir"]]:
            for optimization in ["1", "0"]:
                result = subprocess.run(
                    [str(binary), *mode, str(path)], capture_output=True, text=True,
                    env={**env, "FLUX_OPTIMIZE": optimization}, check=True,
                )
                assert result.stderr == ""
                assert (result.stdout == expected) == (case == "control")
                if case == "mutant":
                    assert result.stdout == expected.replace("(1b, 1b)", "(1b, 0b)")
print("Control passed and sentinel mutant rejected in all four routes/policies")
PY
```
