"""Verify the pinned converter's handoff to a separate canonical compiler."""
import argparse
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


def invoke(binary, directory, *arguments):
    result = subprocess.run(
        [binary, *arguments], cwd=directory, capture_output=True, text=True, timeout=15
    )
    if result.returncode or result.stderr:
        raise AssertionError((arguments, result.returncode, result.stdout, result.stderr))
    return result.stdout


def check_graph(converter, canonical):
    with TemporaryDirectory(prefix="flux-archive-graph-") as name:
        root = Path(name).resolve()
        scripts = {
            "root.flx": '<< "./deps/library.flx" : left\n<< "./deps/library.flx" : right\n!^ =>\n    ! print (left.answer, right.answer)\n',
            "deps/library.flx": 'answer : z^s := ^ =>\n    @[ ^: "stop"] 9z\n>> (answer)\n',
        }
        (root / "deps").mkdir()
        for path, source in scripts.items():
            (root / path).write_text(source, encoding="utf-8")
        args = ("migrate", "--from", "0.47", "--to", "current", "--graph", "root.flx")
        first = invoke(converter, root, *args)
        assert first == invoke(converter, root, *args)
        graph = json.loads(first)
        assert graph["root"] == str(root / "root.flx")
        assert len(graph["files"]) == 1
        assert graph["files"][0]["path"] == str(root / "deps/library.flx")
        for path, source in scripts.items():
            assert (root / path).read_text(encoding="utf-8") == source
        candidate = graph["files"][0]["source"]
        (root / "deps/library.flx").write_text(candidate, encoding="utf-8")
        assert invoke(canonical, root, "check", "root.flx") == ""
        assert invoke(canonical, root, "run-hir", "root.flx") == "(err stop, err stop)\n"


def check_applicatio(converter, canonical):
    with TemporaryDirectory(prefix="flux-archive-applicatio-") as name:
        root = Path(name)
        source = 'inc(x:z): z := + x 1z\nn := 2n\narr := #*[n] [3z 4z]\nresult := @ inc 3z\n!^ =>\n    ! print (,. arr, result)\n'
        (root / "root.flx").write_text(source, encoding="utf-8")
        candidate = invoke(converter, root, "migrate", "--from", "0.88", "--to", "current", "root.flx")
        assert candidate == source.replace("#*[n]", "#* [n]")
        assert (root / "root.flx").read_text(encoding="utf-8") == source
        (root / "checked.flx").write_text(candidate, encoding="utf-8")
        assert invoke(canonical, root, "check", "checked.flx") == ""
        assert invoke(canonical, root, "run-hir", "checked.flx") == "([3 4], 4)\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pinned_converter", type=Path)
    parser.add_argument("canonical_compiler", type=Path)
    args = parser.parse_args()
    frozen = args.pinned_converter.resolve(strict=True)
    live = args.canonical_compiler.resolve(strict=True)
    check_graph(frozen, live)
    check_applicatio(frozen, live)
    print("Both archived migration handoff controls passed.")
