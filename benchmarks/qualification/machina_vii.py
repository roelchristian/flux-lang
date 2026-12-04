"""Pinned scalar workload generator retained for Programme C qualification."""

PHASES = ("parse_ns", "resolve_ns", "infer_ns", "elaborate_ns", "eval_ns")
COUNTERS = (
    "hir_dispatches", "lexical_lookups", "lexical_frame_probes", "lexical_value_clones",
    "type_queries", "type_evidence_hits", "instance_frames", "call_preparations",
    "direct_value_buffers", "checked_unary_value_buffers", "partial_backings",
    "shared_callable_copies", "user_closure_builds",
)


def case(name, defs, actual, expect, suffix="z"):
    return name, f"""{defs}
! =>
    ? =>
        = ({actual}) {expect}{suffix} : 0n
        _ : 1n
"""


def workloads():
    n = 8000
    total = n * (n + 1) // 2
    squares = n * (n + 1) * (2 * n + 1) // 6
    yield case(
        "tail-recursion",
        """loop(n:n, total:z):z := ? =>
    = n 0n : total
    _ : loop (- n 1n) (+ total 1z)
""",
        f"loop {n}n 0z", n,
    )
    yield case(
        "direct-scalar",
        """poly(x:z):z := + (* x x) (* 3z x)
loop(n:z, total:z):z := ? =>
    = n 0z : total
    _ : loop (- n 1z) (+ total (poly n))
""",
        f"loop {n}z 0z", squares + 3 * total,
    )
    yield case(
        "captured-callback",
        """factory(bias:z):z -> z := \\x -> + (* x x) bias
compute := factory 7z
""",
        f"+/ (@: compute (.. 1z {n}z))", squares + 7 * n,
    )
    yield case(
        "polymorphic-callback",
        """identity(x) := x
forward(f:~a -> ~a, xs:[~a]):[~a] := @: f xs
""",
        f"+/ (forward &identity (.. 1z {n}z))", total,
    )
    yield case(
        "aligned-callback",
        "",
        f"+/ (@:2 + (.. 1z {n}z) (.. 1z {n}z))", 2 * total,
    )
    yield case(
        "packed-expression",
        f"a := :r (form [{n}n] (.. 1z {n}z))\nb := + (* a 3r) 2r",
        "?! .: [] (+/ b)", 3 * total + 2 * n, "r",
    )
    # The independently predicted result is true at each sampled position.
    # Boundary and midpoint samples check the full-width fused/control pair
    # without introducing a scalar callback across the output.
    yield "fused-comparison", f"""a := :r (form [{n}n] (.. 1z {n}z))
b := <= (-: a) a
! =>
    ? =>
        && (== (dim b) [{n}n]) (&& (?! .: [1n] b) (&& (?! .: [{n // 2}n] b) (?! .: [{n}n] b))) : 0n
        _ : 1n
"""
