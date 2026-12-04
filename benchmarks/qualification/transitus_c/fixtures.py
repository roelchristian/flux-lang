"""T.C.01 declared workload bytes and independent expected outputs."""

from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import sys

BENCH = Path(__file__).resolve().parents[2]
ROOT = BENCH.parent
sys.path.insert(0, str(BENCH))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from machina_vii import workloads as scalar_workloads
from transitus import unique_pairs

MANIFEST = Path(__file__).with_name("manifest.json")
SCHEMA = "flux-transitus-c-manifest-v1"
BASE_REVISION = "67082c45c14e2d898df8e759f82d23f56c94017a"


@dataclass(frozen=True)
class Fixture:
    name: str
    source: bytes
    stdout: bytes
    status: int
    latency_class: str
    roles: tuple[str, ...]
    vm_paths: tuple[str, ...]


def render_fixture(name):
    # Exactly the same startup aggregate in both arms. The control does no
    # printing, but the source still eagerly constructs and publishes values.
    values = range(1, 1025)
    source = "values := [" + " ".join(f"{i}z" for i in values) + "]\n"
    if name == "render-heavy":
        return ((source + "!^ =>\n    ! print values\n").encode("ascii"),
                ("[" + " ".join(map(str, values)) + "]\n").encode("ascii"))
    if name == "render-free":
        return (source + "!^ =>\n    ()\n").encode("ascii"), b""
    raise ValueError(f"unknown rendered fixture {name}")


def digest(value):
    return hashlib.sha256(value).hexdigest()


def load_fixtures(path=MANIFEST):
    document = json.loads(path.read_bytes(), object_pairs_hook=unique_pairs)
    if (document.get("schema"), document.get("release"), document.get("prerequisite_revision")) != (
        SCHEMA, "T.C.01", BASE_REVISION,
    ):
        raise ValueError("wrong T.C.01 fixture manifest identity")
    declared = document.get("fixtures")
    if not isinstance(declared, list) or not declared:
        raise ValueError("need non-empty fixture manifest")
    cases = {}
    scalar = dict(scalar_workloads())
    for spec in declared:
        name = spec["name"]
        if name in cases:
            raise ValueError(f"duplicate fixture {name}")
        template = spec.get("source")
        generator = spec.get("generator")
        if bool(template) == bool(generator):
            raise ValueError(f"{name}: declare exactly one source")
        stdout = spec.get("stdout", "").encode("utf-8")
        if template:
            selected = (ROOT / template).resolve()
            if not selected.is_relative_to(BENCH) or not selected.is_file():
                raise ValueError(f"{name}: expected a repository benchmark source")
            source = selected.read_bytes()
        elif generator == "machina_vii.workloads":
            source = scalar[name].encode("ascii")
        elif generator == "render_fixture":
            if "stdout" in spec:
                raise ValueError(f"{name}: render fixture must use the independent oracle")
            source, stdout = render_fixture(name)
        else:
            raise ValueError(f"{name}: unknown fixture generator {generator}")
        if digest(source) != spec["source_sha256"] or digest(stdout) != spec["stdout_sha256"]:
            raise ValueError(f"{name}: fixture hash drift")
        if type(spec["status"]) is not int or not 0 <= spec["status"] <= 255:
            raise ValueError(f"{name}: invalid authored status")
        if spec["latency_class"] not in ("short", "long") or not spec["roles"] or not spec["vm_paths"]:
            raise ValueError(f"{name}: missing fixture classification or VM witnesses")
        cases[name] = Fixture(name, source, stdout, spec["status"], spec["latency_class"],
                              tuple(spec["roles"]), tuple(spec["vm_paths"]))
    return cases
