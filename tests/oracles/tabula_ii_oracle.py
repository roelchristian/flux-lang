#!/usr/bin/env python3
"""Independent bounded Tabula II semantics and portable data-exchange checks.

Run against a locked canonical Flux release. An optional canonical baseline is used
only for the genuinely shared relational subset. No timing is included.
"""
import argparse
from fractions import Fraction
from itertools import product
import json
import math
from pathlib import Path
from random import Random
import subprocess
import sys
from tempfile import TemporaryDirectory

from oracle_fixture import concat_lines, expr_program, process_env, run_fixture, sha256, tupled, vector
from oracle_fixture import Case, location, run_case


SEED = 0xF1026


def optional(value):
    return "?0" if value is None else f"?1 {value}"


def literal_optional(value, suffix):
    return "?0" if value is None else f"(?1 {value}{suffix})"


def bool_text(value):
    return f"{int(value)}b"


def vector_tuple(rows):
    return vector(tupled(*row) for row in rows)


def key_cases(rng, index):
    """Enumerate all candidate pairs independently; retain authored row IDs."""
    left = [rng.choice([None, 0, 1, 2, 8]) for _ in range(rng.randrange(12))]
    right = [rng.choice([None, 0, 1, 2, -8]) for _ in range(rng.randrange(12))]
    definitions = [
        '<< "opt"\n<< "df"',
        'row ::\n    k:?z\n    tag:n',
        'tag(x:row):n := .tag x',
        'tag_or(x:?row):n := ?? 0n (opt.map &tag x)',
        'pair(x:(row,row)):(n,n) := (.tag .1 x, .tag .2 x)',
        'leftpair(x:(row,?row)):(n,n) := (.tag .1 x,tag_or .2 x)',
    ]
    for side, values in (("l", left), ("r", right)):
        rows = [f"row {{k := {literal_optional(key, 'z')}, tag := {i}n }}"
                for i, key in enumerate(values, 1)]
        definitions.append(f"{side}:#row := #{vector(rows)}")
    pairs = [(i, j) for (i, x), (j, y) in product(enumerate(left, 1), enumerate(right, 1)) if x == y]
    left_result = [(i, j) for i in range(1, len(left) + 1)
                   for j in [b for a, b in pairs if a == i] or [0]]
    right_result = [(i, j) for j in range(1, len(right) + 1)
                    for i in [a for a, b in pairs if b == j] or [0]]
    full = left_result + [(0, j) for i, j in right_result if not i]
    hit = {i for i, _ in pairs}
    semi = [i for i in range(1, len(left) + 1) if i in hit]
    anti = [i for i in range(1, len(left) + 1) if i not in hit]
    prefix = ["*= &.k &.k", "*? &.k &.k", "df.semi &.k &.k", "df.anti &.k &.k"]
    expected = [vector_tuple(pairs), vector_tuple(left_result), vector(semi), vector(anti)]
    renderers = ["pair", "leftpair", "tag", "tag"]
    exprs = [f".tag ({op} l r)" if fun == "tag" else f":# (df.select &{fun} ({op} l r))"
             for op, fun in zip(prefix, renderers)]
    yield True, Case(f"equi-shared-{index}", expr_program("\n".join(definitions), exprs),
                     concat_lines(*expected))
    definitions.extend([
        '<< "query"',
        'rightpair(x:(?row,row)):(n,n) := (tag_or .1 x, .tag .2 x)',
        'fullpair(x:(?row,?row)):(n,n) := (tag_or .1 x,tag_or .2 x)',
        'ql := query.from l', 'qr := query.from r',
    ])
    extended = ["df.right &.k &.k", "df.full &.k &.k", "df.cross"]
    exprs = [f":# (df.select &{fun} ({op} l r))"
             for op, fun in zip(extended, ["rightpair", "fullpair", "pair"])]
    expected_ext = [vector_tuple(right_result), vector_tuple(full), vector_tuple(
        product(range(1, len(left) + 1), range(1, len(right) + 1))
    )]
    for op, fun in zip(["join", "left", "semi", "anti"], renderers):
        resolved = f"(query.run (query.{op} &.k &.k ql qr))"
        exprs.append(f".tag {resolved}" if fun == "tag" else f":# (df.select &{fun} {resolved})")
    yield False, Case(f"equi-extended-{index}", expr_program("\n".join(definitions), exprs),
                      concat_lines(*expected_ext, *expected))


def time_case(index, left, right, cases, suffix, source_lits=None):
    declarations = [
        '<< "df"\n<< "opt"',
        f'lt:[{suffix}] := {vector(source_lits[0]) if source_lits else vector(left, suffix)}',
        f'rt:[{suffix}] := {vector(source_lits[1]) if source_lits else vector(right, suffix)}',
        'l := #: .{ time := lt }',
        f'rid:[n] := {vector(range(1, len(right) + 1), "n")}',
        'r := #: .{ time := rt, tag := rid }',
        f'hit(x:?.{{ time:{suffix}, tag:n }}):?n := opt.map &.tag x',
    ]
    outputs, expected = [], []
    for direction, tolerance, tolerance_source in cases:
        outputs.append(f"@: &hit (.2 (df.asof &.time &.time {direction}z {tolerance_source} l r))")
        result = []
        for x in left:
            # Exact distance for integer/rational data and binary64's actual
            # represented numbers. No sliding cursor, bisect, rounding or overflow.
            x = Fraction(x)
            eligible = []
            for j, y in enumerate(right, 1):
                distance = abs(Fraction(y) - x)
                side = y <= x
                if ((direction < 0 and not side) or (direction > 0 and y < x)
                        or (tolerance is not None and distance > tolerance)):
                    continue
                # A backward tie selects the last equal right row. Forward
                # chooses the first. Nearest prefers a backward candidate.
                backward = direction < 0 or (direction == 0 and side)
                eligible.append((distance, not backward, -j if backward else j, j))
            result.append(optional(min(eligible)[-1] if eligible else None))
        expected.append(vector(result))
    return Case(f"asof-{index}", expr_program("\n".join(declarations), outputs),
                concat_lines(*expected))


def generated_asof(rng, index):
    left = sorted(rng.randrange(-8, 9) for _ in range(rng.randrange(12)))
    right = sorted(rng.randrange(-8, 9) for _ in range(rng.randrange(12)))
    tolerance = rng.randrange(5)
    return time_case(index, left, right, [
        (-1, None, "?0"), (0, tolerance, f"(?1 {tolerance}z)"), (1, 0, "(?1 0z)"),
    ], "z")


def sample_rows(rng):
    # Nonadjacent groups, duplicate values/order positions, valid zero,
    # absent ordering value, and signed group keys.
    return [(rng.randrange(-2, 3), rng.choice([None, -2, 0, 0, 2]),
             rng.randrange(-5, 7), rng.choice([False, True]))
            for _ in range(rng.randrange(20))]


def data_source(rows):
    groups = vector([a for a, _, _, _ in rows], "z")
    order = vector(literal_optional(b, "z") for _, b, _, _ in rows)
    values = vector([c for _, _, c, _ in rows], "z")
    flags = vector(bool_text(d) for _, _, _, d in rows)
    return concat_lines(
        '<< "df"\n<< "query"',
        f'groups:[z] := {groups}',
        f'ord:[?z] := {order}',
        f'vals:[z] := {values}',
        f'flags:[b] := {flags}',
        'rows := #: .{ bucket := groups, slot := ord, item := vals, good := flags }',
    )


def group_case(index, rows):
    groups = {}
    for key, _, value, flag in rows:
        groups.setdefault(key, []).append((value, flag))
    operations = [
        ("countby", "", len, ""),
        ("ndistinctby", " &.item", lambda group: len({x for x, _ in group}), ""),
        ("sumby", " &.item", lambda group: sum(x for x, _ in group), ""),
        ("prodby", " &.item", lambda group: math.prod(x for x, _ in group), ""),
        ("meanby", " &.item", lambda group: optional(Fraction(sum(x for x, _ in group), len(group))), ""),
        ("medianby", " &.item", lambda group: optional(quantile(group, Fraction(1, 2))), ""),
        ("quantileby", " &.item", lambda group: optional(quantile(group, Fraction(1, 4))), " (/ 1q 4q)"),
        ("varby", " &.item", lambda group: optional(variance(group)), ""),
        ("covby", " &.item &.squared", lambda group: optional(covariance(group)), ""),
        ("firstby", " &.item", lambda group: group[0][0], ""),
        ("lastby", " &.item", lambda group: group[-1][0], ""),
        ("minby", " &.item", lambda group: min(x for x, _ in group), ""),
        ("maxby", " &.item", lambda group: max(x for x, _ in group), ""),
        ("allby", " &.good", lambda group: bool_text(all(y for _, y in group)), ""),
        ("anyby", " &.good", lambda group: bool_text(any(y for _, y in group)), ""),
    ]
    definitions = data_source(rows)
    definitions += concat_lines(
        'plus := #: .{ bucket := groups, item := vals, squared := * vals vals, good := flags }',
        'summ(k:z,t:#.{bucket:z, slot:?z, item:z, good:b }) :=',
        '    .{ key := k, count := # t, total := +/ .item t }',
        'deferred := query.run (query.aggregate &.bucket &summ (query.from rows))',
        'eager := df.agg &.bucket &summ rows',
    )
    outputs, expected = [], []
    for op, extra, oracle, lead in operations:
        table = "plus" if op == "covby" else "rows"
        definitions += f"{op} := df.{op}{lead} &.bucket{extra} {table}\n"
        outputs.append(f"(.key {op}, .value {op})")
        expected.append(tupled(vector(groups), vector(oracle(group) for group in groups.values())))
    out = tupled(vector(groups), vector(map(len, groups.values())),
                 vector(sum(x for x, _ in group) for group in groups.values()))
    for name in ("deferred", "eager"):
        outputs.append(f"(.key {name}, .count {name}, .total {name})")
        expected.append(out)
    return Case(f"grouped-{index}", expr_program(definitions, outputs), concat_lines(*expected))


def quantile(group, p):
    values = sorted(x for x, _ in group)
    i, j = divmod(p * (len(values) - 1), 1)
    return Fraction(values[i]) if not j else values[i] * (1 - j) + values[i + 1] * j


def variance(group):
    xs = [x for x, _ in group]
    n = len(xs)
    return (Fraction(sum(x*x for x in xs), n) - Fraction(sum(xs), n)**2)


def covariance(group):
    xs = [x for x, _ in group]
    ys = [x*x for x in xs]
    n = len(xs)
    return Fraction(sum(x*y for x, y in zip(xs, ys)), n) - Fraction(sum(xs)*sum(ys), n*n)


def window_case(index, rows, offset, width):
    outputs = [
        "df.rownum &.bucket &.slot rows",
        "df.rank &.bucket &.slot rows",
        "df.denserank &.bucket &.slot rows",
        f"df.lag {offset}n &.bucket &.slot &.item rows",
        f"df.lead {offset}n &.bucket &.slot &.item rows",
        "df.cumsum &.bucket &.slot &.item rows",
        f"df.rollmean {width}n &.bucket &.slot &.item rows",
    ]
    data = [[None] * len(rows) for _ in outputs]
    for key in {x[0] for x in rows}:
        ordering = [i for i, row in enumerate(rows) if row[0] == key]
        ordering.sort(key=lambda i: (rows[i][1] is not None, rows[i][1]))
        sorted_keys = [rows[i][1] for i in ordering]
        vals = [rows[i][2] for i in ordering]
        for j, position in enumerate(ordering):
            lag = vals[j-offset] if j >= offset else None
            lead = vals[j+offset] if j + offset < len(vals) else None
            mean = Fraction(sum(vals[j-width+1:j+1]), width) if j >= width-1 else None
            expected = [j+1, sorted_keys.index(sorted_keys[j])+1, len(set(sorted_keys[:j+1])),
                        optional(lag), optional(lead), sum(vals[:j+1]), optional(mean)]
            for column, value in zip(data, expected):
                column[position] = value
    return Case(f"window-{index}", expr_program(data_source(rows), outputs),
                concat_lines(*(vector(out) for out in data)))


def query_case(index, rows, limit):
    source = data_source(rows) + concat_lines(
        'pick(r:.{bucket:z, slot:?z, item:z, good:b }) := .{ key := .bucket r, value := .item r }',
        'accept(r:.{bucket:z, slot:?z, item:z, good:b }):b := && .good r (> .item r -3z)',
        'plans := query.from rows',
        'kept := query.filter &accept plans',
        'picked := query.select &pick kept',
        'unique := query.distinct picked',
        'ranked := query.sort &.value 1b unique',
        f'queryout := query.run (query.limit {limit}n ranked)',
        f'eager := [: {limit}n (<: &.value (df.distinct (df.select &pick (?: &accept rows))))',
    )
    pairs = list(dict.fromkeys((key, x) for key, _, x, flag in rows if flag and x > -3))
    pairs.sort(key=lambda row: -row[1])
    pairs = pairs[:limit]
    first, second = zip(*pairs) if pairs else ([], [])
    expected = tupled(vector(first), vector(second))
    return Case(f"query-order-{index}", expr_program(source,
                ["(.key queryout, .value queryout)", "(.key eager, .value eager)"]),
                concat_lines(expected, expected))


def reshape_case(index, triples):
    definitions = concat_lines(
        '<< "df"',
        'cell ::\n    id:z\n    label:s\n    item:z',
        'cells:#cell := #[' + ' '.join(
            f'cell {{ id:={key}z, label:="{name}", item:={value}z }}'
            for key, name, value in triples
        ) + ']',
        'wide := df.pivot &.id &.label &.item cells',
        'lookx(c:{s:z}):?z := .: "x" c',
        'looky(c:{s:z}):?z := .: "y" c',
        'inspect(c:cell):[(s,z)] := [("raw", .item c) ("derived",(* 2z .item c))]',
        'narrow := df.unpivot &inspect cells',
        'unpack(x:(cell,s,z)):(z,s,z) := (.id .1 x, .2 x, .3 x)',
        'twice(x:cell):[z] := [.item x (* 2z .item x)]',
    )
    table = {}
    for key, label, value in triples:
        table.setdefault(key, {})[label] = value
    out = [
        tupled(vector(table), *(vector(optional(r.get(k)) for r in table.values())
                               for k in ("x", "y"))),
        vector_tuple((key, tag, transformed)
                     for key, _, value in triples
                     for tag, transformed in [("raw", value), ("derived", 2 * value)]),
        str(2 * len(triples)),
    ]
    source = expr_program(definitions, [
        '(.key wide,@: &lookx .cells wide,@: &looky .cells wide)',
        ':# (df.select &unpack narrow)', '# (df.explode &twice cells)',
    ])
    return Case(f"reshape-{index}", source, concat_lines(*out))


def fault_case(name, definitions, bad, fragment, limits=()):
    source = expr_program(definitions, ['"before"', bad, '"skipped"'])
    return Case(name, source, "before\n", 1, ("R0001", fragment), limits=limits)


def fixed():
    yield False, time_case("fixed-duplicate-boundaries",
        [0, 1, 2, 5, 6, 9, 10], [1, 1, 5, 7, 10], [
            (0, None, "?0"), (-1, 1, "(?1 1z)"), (1, None, "?0"),
        ], "z")
    yield False, time_case("fixed-real-nearest-exact",
        [-0.0, 1e-100, 1., 1e308], [-1., 1.], [
            (0, None, "?0"), (-1, 1., "(?1 1r)"), (1, 1e308, "(?1 1e308r)"),
        ], "r",
        (["-0.0r", "1e-100r", "1r", "1e308r"], ["-1r", "1r"]))
    yield False, time_case("fixed-exact-decimal", [Fraction(120, 100), Fraction(300, 100)],
        [Fraction(110, 100), Fraction(130, 100), Fraction(320, 100)],
        [(0, Fraction(10, 100), "(?1 0.10d)")], "d",
        (["1.20d", "3.00d"], ["1.10d", "1.300d", "3.200d"]))
    margin = 10 ** 80
    yield False, time_case("fixed-wide-adjacent", [margin, margin+2, margin+5],
        [margin-1, margin+1, margin+6], [(0, 1, "(?1 1z)")], "z")
    for label, rows in [
        ("empty", []),
        ("ties", [(1, None, 3, True), (2, 0, -1, True), (1, -1, 2, False),
                  (1, None, 3, True), (2, 0, 0, True), (1, 0, 5, True)]),
    ]:
        yield False, group_case(label, rows)
        yield False, window_case(label, rows, 1, 2)
        yield False, query_case(label, rows, 3)
    definition = concat_lines(
        '<< "df"',
        'keys:[?d] := [?1 1.20d ?0 ?1 1.2d ?1 3.0d ?0]',
        't := #: .{ k := keys, x := [1z 2z 3z 0z 4z], y := [-1z -2z -3z 0z -4z] }',
        'counts := @@ &df.countby (&.k,t)',
        'sds := df.sdby &.k &.x t',
        'rs := df.corby &.k &.x &.y t',
    )
    yield False, Case("grouped-first-representation-and-ties",
        expr_program(definition, ["(.key counts, .value counts)", ".value sds", ".value rs"]),
        "([?1 1.20 ?0 ?1 3.0], [2 2 1])\n[?1 1 ?1 1 ?1 0]\n[?1 -1 ?1 -1 ?0]\n")
    definition = concat_lines(
        '<< "df"',
        'samples:[?z] := [?0 ?1 9z ?0 ?1 5z]',
        't := #: .{ g := [1n 1n 2n 2n], pos := [2n 1n 2n 1n], x := samples }',
    )
    yield False, Case("window-retains-nested-absence",
        expr_program(definition, ["df.lag 0n &.g &.pos &.x t", "df.lag 1n &.g &.pos &.x t"]),
        "[?1 ?0 ?1 ?1 9 ?1 ?0 ?1 ?1 5]\n[?1 ?1 9 ?0 ?1 ?1 5 ?0]\n")
    yield False, reshape_case("empty", [])
    yield False, reshape_case("order", [(7, "y", 3), (2, "x", -4), (7, "x", 5), (9, "y", 0)])
    duplicate = '<< "df"\nt := #: .{ group := [2z 2z], lab := ["x" "x"], v := [3z 5z] }'
    yield False, fault_case("pivot-rejects-duplicate", duplicate,
                           "# (df.pivot &.group &.lab &.v t)", "duplicate row/column key")
    yield False, fault_case("cross-limit-before-pairs",
                            '<< "df"\nt := #: .{ id := [1z 2z 3z 4z] }',
                            "# (df.cross t t)", "cross join output row limit",
                            (("FLUX_MAX_ELEMENTS", "6"),))
    yield False, fault_case("asof-rejects-unsorted",
                            '<< "df"\nt := #: .{ id := [1z 2z 0z] }',
                            "# (df.asof &.id &.id 0z ?0 t t)", "as-of right keys must be sorted")
    definitions = concat_lines(
        '<< "df"\n<< "query"',
        't := #: .{ item := [2q 0q 1q] }',
        'callback(x:.{item:q }) := .{ output := / 1q .item x }',
        'plan := query.select &callback (query.from t)',
    )
    yield False, Case("query-explain-is-deferred",
        expr_program(definitions, ["query.explain plan", '"made plan"']),
        "Project <- Source\nmade plan\n")
    source = expr_program(definitions, [
        '"made plan"', "# (query.run (query.limit 1n plan))", '"skipped"',
    ])
    yield False, Case("query-limit-keeps-upstream-failure", source, "made plan\n", 1,
                     ("R0001", location(source, "/ 1q .item"), "division by zero"))
    definitions = data_source([(2, None, 3, True), (2, 1, 4, False), (1, 0, -1, True)])
    definitions += concat_lines(
        'none:?z := ?0',
        'keyfail(r:.{bucket:z, slot:?z, item:z, good:b }):z :=',
        '    ? =>',
        '        = .bucket r 1z : ?! none',
        '        _ : .bucket r',
        'valuefail(r:.{bucket:z, slot:?z, item:z, good:b }):z := // 9z 0z',
    )
    source = expr_program(definitions, [
        '"before"', "# (df.sumby &keyfail &valuefail rows)", '"skipped"',
    ])
    yield False, Case("group-key-phase-before-value-callback", source, "before\n", 1,
                     ("R0001", location(source, "?! none"), "cannot unwrap ?0"))


def specimens(count):
    yield from fixed()
    rng = Random(SEED)
    for index in range(count):
        yield from key_cases(rng, index)
        yield False, generated_asof(rng, index)
        rows = sample_rows(rng)
        yield False, group_case(index, rows)
        yield False, window_case(index, rows, rng.randrange(4), rng.randrange(1, 6))
        yield False, query_case(index, rows, rng.randrange(10))
        pairs = list(product(range(5), ["x", "y"]))
        rng.shuffle(pairs)
        triples = [(key, label, rng.randrange(-9, 10))
                   for key, label in pairs[:rng.randrange(len(pairs) + 1)]]
        yield False, reshape_case(index, triples)


PORTABLE_TYPES = 'reading ::\n    id:z\n    signal:?r\n    note:s'


def exchange_source(fmt):
    return concat_lines(
        f'<< "{fmt}" : wire',
        PORTABLE_TYPES,
        'samples:#reading := #[reading {id:=1z, signal:=?0, note:="north" }'
        ' reading {id:= -2z, signal:=?1 (-0.0r), note:="east" }'
        ' reading {id:=3z, signal:=?1 1.5r, note:="west" }]',
        'empty:#reading := #[]',
        f'out := wire.write "measurements.{fmt}" samples',
        f'inbound:!(#reading^dataerr) := wire.read "measurements.{fmt}"',
        f'emptyout := wire.write "empty.{fmt}" empty',
        f'emptyin:!(#reading^dataerr) := wire.read "empty.{fmt}"',
        '!^ =>',
        '    first := ! out',
        '    ! print first',
        '    ! print (^ =>',
        '        copied := ^? ! inbound',
        '        (.id copied, .signal copied, .note copied)',
        '    )',
        '    ! print (^ =>',
        '        ^? ! emptyout',
        '        copy := ^? ! emptyin',
        '        (# copy, .id copy)',
        '    )',
    )


def successful(result, label):
    if result.returncode or result.stderr:
        raise AssertionError(f"{label}: status {result.returncode}; stderr {result.stderr!r}")
    return result.stdout.decode("utf-8").replace("\r\n", "\n")


def test_exchange(binary, external):
    if external:
        import pyarrow as pa
        import pyarrow.ipc as ipc
        import pyarrow.parquet as pq
    outcomes = 0
    for fmt, opt, mode in product(("arrow", "parquet"), (0, 1), ("", "run-hir")):
        with TemporaryDirectory(prefix="flux-tabula-wire-") as directory:
            root = Path(directory).resolve()
            entry = root / "exercise.flx"
            env = process_env({"FLUX_OPTIMIZE": str(opt)})

            def execute(source, label, command=mode):
                nonlocal outcomes
                result = run_fixture(binary, entry, source.encode("ascii") if source is not None else None,
                                     mode=command, relative=True, cwd=root, env=env, input=b"", timeout=20)
                output = successful(result, f"{fmt} {label}")
                outcomes += 1
                return output

            source = exchange_source(fmt)
            expect = "ok ()\nok ([1 -2 3], [?0 ?1 -0 ?1 1.5], [north east west])\nok (0, [])\n"
            checked = execute(source, "check", "check")
            files = {entry.name}
            if checked or {p.name for p in root.iterdir()} != files or entry.read_bytes() != source.encode("ascii"):
                raise AssertionError("checking a suspended exchange action created observable output")
            # Reuse the checked fixture verbatim; the check above proved it
            # neither wrote data nor left a staging file.
            actual = execute(None, "round trip")
            if actual != expect:
                raise AssertionError(f"{fmt} typed round trip: {actual!r} != {expect!r}")
            wire = root / f"measurements.{fmt}"
            empty = root / f"empty.{fmt}"
            magic = b"ARROW1" if fmt == "arrow" else b"PAR1"
            original = wire.read_bytes()
            files.update((wire.name, empty.name))
            for data in (original, empty.read_bytes()):
                if not (data.startswith(magic) and data.endswith(magic)):
                    raise AssertionError(f"{fmt} did not write a portable file envelope")
            refuse = concat_lines(
                f'<< "{fmt}" : wire', PORTABLE_TYPES,
                'different:#reading := #[]',
                '!^ =>',
                f'    response := ! wire.write "{wire.name}" different',
                '    ! print response',
            )
            actual = execute(refuse, "no clobber")
            if not actual.startswith("err dataio exists") or wire.read_bytes() != original:
                raise AssertionError(f"{fmt} no-clobber or typed exists outcome changed: {actual!r}")
            if {p.name for p in root.iterdir()} != files:
                raise AssertionError(f"{fmt} published a temporary output")
            unsupported = concat_lines(
                f'<< "{fmt}" : wire',
                'qrow ::\n    x:q\ndrow ::\n    x:d\nzrow ::\n    x:z',
                'qvals:#qrow := #[qrow {x:=/ 1q 3q }]',
                'dvals:#drow := #[drow {x:=1.20d }]',
                'zvals:#zrow := #[zrow {x:=18446744073709551616z }]',
                '!^ =>',
                '    a := ! wire.write "bad-q" qvals',
                '    b := ! wire.write "bad-d" dvals',
                '    c := ! wire.write "bad-z" zvals',
                '    ! print a', '    ! print b', '    ! print c',
            )
            actual = execute(unsupported, "unsupported")
            types = [line.split(" ", 2)[:2] for line in actual.splitlines()]
            if types != [["err", "dataschema"], ["err", "dataschema"], ["err", "datarange"]]:
                raise AssertionError(f"{fmt} unsupported exact values were not typed failures: {actual!r}")
            if {p.name for p in root.iterdir()} != files:
                raise AssertionError(f"{fmt} partially published an unsupported value")
            corrupt = root / f"truncated.{fmt}"
            corrupt.write_bytes(original[:len(magic)+1])
            import_source = concat_lines(
                f'<< "{fmt}" : wire', PORTABLE_TYPES,
                f'inbound:!(#reading^dataerr) := wire.read "{corrupt.name}"',
                '!^ =>', '    a := ! inbound', '    ! print a',
            )
            actual = execute(import_source, "truncated")
            if not actual.startswith("err invaliddata"):
                raise AssertionError(f"{fmt} truncated input was not a typed decoding failure: {actual!r}")
            if external:
                def read(path):
                    if fmt == "parquet":
                        return pq.read_table(path)
                    with path.open("rb") as src:
                        return ipc.open_file(src).read_all()

                external_table = read(wire)
                want = {"id": [1, -2, 3], "signal": [None, -0.0, 1.5],
                        "note": ["north", "east", "west"]}
                got = external_table.to_pydict()
                if list(got) != list(want) or got != want or math.copysign(1, got["signal"][1]) != -1:
                    raise AssertionError(f"{fmt} external decoder disagrees: {got!r}")
                external_empty = read(empty)
                if external_empty.schema != external_table.schema or external_empty.num_rows:
                    raise AssertionError(f"{fmt} external empty schema disagrees")
                filename = root / f"foreign.{fmt}"
                table = pa.table({
                    "id": pa.array([9, -8], type=pa.int64()),
                    "signal": pa.array([3.2, None], type=pa.float64()),
                    "note": pa.array(["new", "site"], type=pa.string()),
                })
                if fmt == "parquet":
                    pq.write_table(table, filename, compression="NONE", use_dictionary=False,
                                   write_statistics=False, version="2.6")
                else:
                    # Independent stream producer: the Flux writer uses IPC file framing.
                    with filename.open("wb") as sink, ipc.new_stream(sink, table.schema) as stream:
                        stream.write_table(table)
                foreign_source = import_source.replace(corrupt.name, filename.name).replace(
                    "! print a", "! print (^ =>\n        t := ^? a\n        (.id t, .signal t, .note t)\n    )"
                )
                actual = execute(foreign_source, "independent input")
                expected = "ok ([9 -8], [?1 3.2 ?0], [new site])\n"
                if actual != expected:
                    raise AssertionError(f"{fmt} did not decode independent input: {actual!r}")
    return outcomes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--baseline", type=Path, help="optional canonical binary for shared joins")
    parser.add_argument("--cases", type=int, default=12, help="generated inputs per family (0–64)")
    parser.add_argument("--match", default="", help="restrict specimen names by substring")
    parser.add_argument("--exchange", action="store_true", help="include binary file tests")
    parser.add_argument("--pyarrow", action="store_true", help="require independent PyArrow interop; implies --exchange")
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    if not 0 <= args.cases <= 64:
        parser.error("--cases must be 0–64")
    candidate = args.candidate.resolve(strict=True)
    baseline = args.baseline.resolve(strict=True) if args.baseline else None
    records = []
    wire = 0
    faults = False
    for shared, case in specimens(args.cases):
        if args.match not in case.name:
            continue
        arms = [("candidate", candidate)]
        if shared and baseline:
            arms.insert(0, ("baseline", baseline))
        result = run_case(arms, case)
        records.append(result)
        if result["errors"]:
            print(json.dumps(result, indent=2), file=sys.stderr)
            faults = True
            break
    if not faults and (args.exchange or args.pyarrow):
        try:
            wire = test_exchange(candidate, args.pyarrow)
        except (AssertionError, ImportError, OSError, subprocess.TimeoutExpired) as error:
            print(str(error), file=sys.stderr)
            faults = True
    if not records and not wire and not faults:
        parser.error("no matching specimens")
    runs = sum(len(item["runs"]) for item in records)
    if args.report:
        args.report.write_text(json.dumps({
            "candidate": {"binary": str(candidate), "sha256": sha256(candidate)},
            "baseline": {"binary": str(baseline), "sha256": sha256(baseline)} if baseline else None,
            "seed": SEED, "generated_sets": args.cases, "cases": records,
            "exchange_outcomes": wire, "external_pyarrow_required": args.pyarrow,
            "passed": not faults,
        }, indent=2) + "\n", encoding="utf-8")
    if not faults:
        print(f"{len(records)} Tabula II specimens matched ({runs} CLI outcomes); "
              f"{wire} portable exchange outcomes"
              f"{' with independent PyArrow' if args.pyarrow else ''}")
    return int(faults)


if __name__ == "__main__":
    raise SystemExit(main())
