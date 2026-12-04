"""Native workload definitions retained for active backend qualification."""

from dataclasses import dataclass, field

@dataclass(frozen=True)
class Workload:
    name: str
    source: str
    # Failure fixtures assert the primary diagnostic, not incidental source excerpts.
    failure: str | None = None
    stdout: str = ""
    limits: dict = field(default_factory=dict)
    route: str | None = None


def check(name, declarations, predicate, route):
    return Workload(
        name,
        f"""{declarations}
! =>
    ? =>
        {predicate} : 0n
        _ : 1n
""",
        route=route,
    )


def workloads():
    n = 8000
    total = n * (n + 1) // 2
    yield check(
        "packed-expression",
        f"""shape(a:array[r]):[n] := dim a
a := :r (form [{n}n] (.. 1z {n}z))
b := + (* a 3r) 2r""",
        f"&& (== (shape b) [{n}n]) (= (?! .: [] (+/ b)) {3 * total + 2 * n}r)",
        None,
    )
    # Keep both the pre-operand fused region and its trivial metadata
    # consumer in HIR; the matrix probe separately proves real VM dispatch.
    yield check(
        "fused-comparison",
        f"""shape(a:array[b]):[n] := dim a
a := :r (form [{n}n] (.. 1z {n}z))
b := <= (-: a) a""",
        f"&& (== (shape b) [{n}n]) "
        f"(&& (?! .: [1n] b) (&& (?! .: [{n // 2}n] b) (?! .: [{n}n] b)))",
        None,
    )

    side = 64
    first = range(1, side + 1)
    last = range(side * (side - 1) + 1, side * side + 1)
    dot = sum(x * y for x, y in zip(first, last))
    last_squares = sum(x * x for x in last)
    yield check(
        "packed-contraction",
        f"""<< arr
multiply(a:array[r], b:array[r]):array[r] := arr.mul a b
a := :r (form [{side}n {side}n] (.. 1z {side * side}z))
gram := multiply a (|: a)""",
        f"&& (== (dim gram) [{side}n {side}n]) "
        f"(&& (= (?! .: [1n {side}n] gram) {dot}r) "
        f"(= (?! .: [{side}n {side}n] gram) {last_squares}r))",
        "nucleus_array_calls",
    )

    yield Workload(
        "dynamic-matrix-shape-failure",
        """<< arr
multiply(a:array[r], b:array[r]):array[r] := arr.mul a b
a := form [2n 2n] [1r 2r 3r 4r]
b := form [3n 1n] [1r 2r 3r]
!^ =>
    ! print "before product"
    ! print dim (multiply a b)
""",
        failure="arr.mul inner dimensions differ",
        stdout="before product\n",
    )

    # Key 0 arrives at slots 3, 6, … in source order. Stable sorting must
    # leave the first three values at slots 3, 6 and 9 after materialisation.
    yield check(
        "deferred-order",
        """<< query
limited(q:query[.{key:z, slot:z}]):#.{key:z, slot:z} := query.run (query.limit 3n q)
samples := #[.{key := % i 3z, slot := i} ; i: .. 1z 6000z]
q := >: .key (query.from samples)
result := .slot (limited q)""",
        "== result [3z 6z 9z]",
        "nucleus_relational_calls",
    )

    yield Workload(
        "deferred-upstream-failure",
        """<< query
rows := #[.{value:=0z}]
keep(r:.{value:z}):b := = (// 1z (.value r)) 1z
terminate(q:query[.{value:z}]):#.{value:z} := query.run (query.limit 0n q)
plan := ?: keep (query.from rows)
!^ =>
    ! print "before query"
    ! print (# (terminate plan))
""",
        failure="division by zero",
        stdout="before query\n",
    )

    # The failed right branch of the dependent generator must remain latent.
    # The same script replayed with a longer demand reaches the fault.
    stream = """<< stream
inc(x:z):z := + x 1z
bad(x:n):stream[z] := stream.repeat (// (:z x) 0z)
choose(x:n):stream[z] := ? (= x 1n) (stream.iterate &inc 8z) (bad x)
plan := stream[y ; x: stream.range 1n 2n, y: choose x]
"""
    yield check(
        "stream-demand",
        stream + """prefix(input:stream[z]):[z] := stream.collect (stream.take 4000n input)
first := prefix plan
again := prefix plan""",
        f"&& (== first again) (&& (= (# first) 4000n) (= (+/ first) {sum(range(8, 4008))}z))",
        "nucleus_stream_calls",
    )

    yield check(
        "stream-capture-escape",
        """<< stream
stage(source:stream[z]):stream[z] := stream.take 3n source
read(source:stream[z]):[z] := stream.collect source
make(seed:z):stream[z] := =>
    advance(x:z):z := + x seed
    stage (stream.iterate &advance seed)
plan := make 8z
first := read plan
again := read plan""",
        "&& (== first [8z 16z 24z]) (== first again)",
        "nucleus_stream_calls",
    )

    # The second generator's callback fails only after two successfully
    # demanded values. The printed marker must survive a fatal failure.
    yield Workload(
        "stream-demand-failure",
        stream.replace("stream.iterate &inc 8z", "[: 2n (stream.iterate &inc 8z)")
        + """prefix(input:stream[z]):[z] := stream.collect (stream.take 3n input)
!^ =>
    ! print "before demand"
    ! print prefix plan
""",
        failure="division by zero",
        stdout="before demand\n",
    )

    contraction = """mapper(x:z, y:z):z := // x y
reducer(x:z, y:z):z := * (* x y) 1000z
!^ =>
    ! print "before contraction"
    ! print reducer/mapper [2z 3z 4z] [1z 1z {last}z]
"""
    # No reducer call may preempt an error in a later mapper invocation.
    for name, last, fault in (
        ("contraction-mapping-failure", 0, "division by zero"),
        ("contraction-reduction-failure", 1, "exact numeric resource bit limit exceeded"),
    ):
        yield Workload(
            name, contraction.format(last=last), failure=fault, stdout="before contraction\n",
            limits={"FLUX_MAX_EXACT_BITS": "10"},
        )
