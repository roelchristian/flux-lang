"""Size-parameterized Flux fixtures with independent, deterministic Python oracles."""

from collections import defaultdict
from dataclasses import dataclass
from fractions import Fraction
import json
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "benchmarks" / "manifest.json"


@dataclass(frozen=True)
class Case:
    id: str
    family: str
    size: str
    items: int
    unit: str
    source: Path
    expected: bytes
    oracle: Path
    inputs: tuple[Path, ...] = ()
    group: str = ""


def program(declarations, *outputs):
    tail = "".join(f"    ! print ({value})\n" for value in outputs)
    return f"{declarations}\n!^ =>\n{tail}"


def sequence(xs):
    return "[" + " ".join(map(str, xs)) + "]"


def tupled(*xs):
    return "(" + ", ".join(map(str, xs)) + ")"


def output(*xs):
    return ("\n".join(map(str, xs)) + "\n").encode("ascii")


def generate(family, n):
    """Return source, expected stdout and relative module files without Flux."""
    total = n * (n + 1) // 2
    squares = n * (n + 1) * (2 * n + 1) // 6
    data = f"(.. 1z {n}z)"
    files = {}
    if family == "scalar-wide":
        huge = 2 ** 100
        src = program(f"input := [ + . {huge}z ; {data}]", "+/ input")
        expected = output(n * huge + total)
    elif family == "real-arithmetic":
        src = program("""advance(x:r):r := + (* x -1r) 0.5r
loop(k:n, x:r):r := ? =>
    = k 0n : x
    _ : loop (- k 1n) (advance x)""", f":z (* 2r (loop {n}n 2r))")
        # The affine involution alternates 2 and -1.5, both exact binary64.
        expected = output(4 if n % 2 == 0 else -3)
    elif family == "complex-arithmetic":
        src = program("""<< cx
quarter := cx.make 0r 1r
turn(k:n, x:cx):cx := ? =>
    = k 0n : x
    _ : turn (- k 1n) (* quarter x)""",
                      f"(:z (cx.re (turn {n}n (cx.make 3r 4r))))")
        expected = output(int(((1j ** (n % 4)) * (3 + 4j)).real))
    elif family == "tail-recursion":
        src = program("""loop(k:n, total:z):z := ? =>
    = k 0n : total
    _ : loop (- k 1n) (+ total (:z k))""", f"loop {n}n 0z")
        expected = output(total)
    elif family == "monomorphic":
        src = program("""poly(x:z):z := + (* x x) (* 3z x)
loop(n:z, total:z):z := ? =>
    = n 0z : total
    _ : loop (- n 1z) (+ total (poly n))""", f"loop {n}z 0z")
        expected = output(squares + 3 * total)
    elif family == "polymorphic":
        src = program("""identity(x) := x
forward(f:~a -> ~a, xs:[~a]):[~a] := @: f xs""", f"+/ (forward &identity {data})")
        expected = output(total)
    elif family == "callbacks":
        src = program("""factory(bias:z):z -> z := \\x -> + (* x x) bias
compute := factory 7z""", f"+/ (@: compute {data})")
        expected = output(squares + 7 * n)
    elif family == "escaping-closures":
        src = program(f"""factory(bias:z):z -> z := \\x -> + bias x
stored := @: factory {data}
invoke(f:z -> z):z := @ f 5z""", "+/ (@: invoke stored)")
        expected = output(total + 5 * n)
    elif family == "dense-pointwise":
        src = program(f"a := :r (form [{n}n] {data})\nb := + (* a 3r) 2r",
                      ":z (?! .: [] (+/ b))")
        expected = output(3 * total + 2 * n)
    elif family == "strided-tensor":
        src = program(f"a := :r (form [{n}n {n}n] (.. 1z {n*n}z))\nt := |: a",
                      f":z (?! .: [1n {n}n] t)", ":z (?! .: [] (+/ (+/ t)))")
        expected = output(n * (n - 1) + 1, n*n * (n*n + 1) // 2)
    elif family == "matrix-contraction":
        src = program(f"""<< arr
a := :r (form [{n}n {n}n] (.. 1z {n*n}z))
g := arr.mul a (|: a)""", "dim g", f":z (?! .: [1n {n}n] g)",
                      f":z (?! .: [{n}n {n}n] g)")
        last = range(n*n - n + 1, n*n + 1)
        expected = output(sequence((n, n)), sum(x*y for x, y in zip(range(1, n+1), last)),
                          sum(x*x for x in last))
    elif family == "sorting-grading":
        src = program(f"""<< arr
rows := [( % (- {n}z i) 17z, i) ; i: {data}]
permutation := arr.grade &.1 rows
ordered := arr.permute permutation rows
slots := @: .2 ordered""",
                      "?! .: 1n slots", f"?! .: {n}n slots",
                      f"+/ (@:2 * slots {data})")
        ordered = sorted(range(1, n + 1), key=lambda i: (n - i) % 17)
        expected = output(ordered[0], ordered[-1],
                          sum(i * slot for i, slot in enumerate(ordered, 1)))
    elif family == "joins-grouping":
        src = program(f"""ledger := #[.{{key := % i 11z, due := i}} ; i: {data}]
accounts := #[.{{key := i, rate := + i 1z}} ; i: .. 0z 10z]
joined := *=[.key]{{key := .1.key, total := * .1.due .2.rate}} ledger accounts
grouped := =:/[.key]{{count := #, total := +/ .total}} joined""",
                      "(# joined, # grouped)", "+/ .total grouped")
        grouped = defaultdict(int)
        for i in range(1, n + 1):
            grouped[i % 11] += i * ((i % 11) + 1)
        expected = output(tupled(n, len(grouped)), sum(grouped.values()))
    elif family == "exact-finance":
        src = program(f"""book := [* (:d i) 0.19d ; i: {data}]
ratios := [/ (:q i) 7q ; i: {data}]""", "+/ book", "+/ ratios")
        cents = 19 * total
        rational = Fraction(total, 7)
        expected = output(f"{cents // 100}.{cents % 100:02}", str(rational))
    elif family == "streaming":
        src = program(f"""<< stream
plan := stream[(* . .) ; stream.range 1n {n+10}n]
prefix := stream.collect ([: {n}n plan)""",
                      "(# prefix, +/ prefix)")
        expected = output(tupled(n, squares))
    elif family == "effects-recovery":
        src = program(f"""<< act
compute(i:z):!(z ^ s) := ! =>
    ? (= (% i 2z) 0z) (^0 "recover") (^1 i)
recover(e:s):z := 2z
run(i:z):!z := ! =>
    ^= (! (compute i)) =>
        e : recover e
pending := @// (@: run """ + data + ")", "+/ (! pending)")
        expected = output(sum(i if i % 2 else 2 for i in range(1, n + 1)))
    elif family == "module-loading":
        src = program('<< "./data.flx" : data', f"data.x{n}")
        files["data.flx"] = f">> x{n}\n" + "".join(f"x{i}:z := + {i}z (* {i}z 2z)\n" for i in range(1, n + 1))
        expected = output(3 * n)
    else:
        raise ValueError(f"no oracle for {family}")
    return src, expected, files


def cases(directory):
    """Materialize deterministic generated case files in a temporary directory."""
    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    if manifest.get("schema") != "flux-ferrum-corpus-v1":
        raise ValueError("unsupported Ferrum corpus manifest")
    rows = []
    for family in manifest["scaled"]:
        name, values = family["family"], family["sizes"]
        if len(values) != 3 or not all(type(n) is int and n > 0 for n in values):
            raise ValueError(f"invalid scale for {name}")
        if values != sorted(set(values)):
            raise ValueError(f"scales for {name} must strictly increase")
        for size, n in zip(("small", "medium", "large"), values):
            case_id = f"{name}/{size}"
            workdir = directory / case_id
            workdir.mkdir(parents=True)
            path = workdir / "main.flx"
            source, expected, files = generate(name, n)
            path.write_bytes(source.encode("ascii"))
            dependencies = []
            for key, content in files.items():
                dependency = workdir / key
                dependency.write_bytes(content.encode("ascii"))
                dependencies.append(dependency)
            rows.append(Case(case_id, name, size, n ** family.get("exponent", 1),
                             family["unit"], path, expected, Path(__file__), tuple(dependencies),
                             family["group"]))
    for fixture in manifest["static"]:
        name = fixture["family"]
        path, expected, oracle = (ROOT / fixture[key] for key in ("source", "expected", "oracle"))
        rows.append(Case(f"{name}/reference", name, "reference", 1,
                         "complete script", path, expected.read_bytes(), oracle,
                         (expected,), fixture["group"]))
    if len({row.id for row in rows}) != len(rows):
        raise ValueError("duplicate Ferrum case identifier")
    return rows
