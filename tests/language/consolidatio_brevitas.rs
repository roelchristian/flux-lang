//! Cross-feature equivalence between plain and compact forms under both policies.
use super::fixture::Fixture;
use flux_lang::{run_source_with_options, ExecutionBackend, RuntimeOptions};

fn compare(base: &str, changes: &[(&str, &str)], expected: &str) {
    let mut compact = base.to_owned();
    for &(plain, symbolic) in changes {
        assert!(
            compact.contains(plain),
            "missing differential operand: {plain}"
        );
        compact = compact.replace(plain, symbolic);
    }
    assert_ne!(base, compact);
    for source in [base, &compact] {
        for optimize in [false, true] {
            let result = ExecutionBackend::Default
                .during(|| {
                    run_source_with_options(
                        source,
                        RuntimeOptions {
                            optimize,
                            ..Default::default()
                        },
                    )
                })
                .unwrap_or_else(|error| panic!("optimize={optimize}: {error}\n{source}"));
            assert_eq!(result.status, 0, "optimize={optimize}: {source}");
            assert_eq!(result.stdout, expected, "optimize={optimize}: {source}");
        }
    }
}

#[test]
fn callbacks_and_counted_application_keep_shadowing_and_operand_order() {
    compare(
        r#"
inc(x:z):z := + x 1z
square(x:z):z := * x x
make : !((z -> z -> z)^ioerr) := !^ =>
    ^? ! print "function"
    &-
operand(label:s, x:z): !(z^ioerr) := !^ =>
    ^? ! print label
    x
mapped := =>
    square := &inc
    @: square [2z 3z]
!^ =>
    ! print (mapped, @: &square [2z 3z], @: &(* _ 2z) [2z 3z])
    ! print @@ (^? ! make) (^? ! operand "left" 8z, ^? ! operand "right" 3z)
"#,
        &[
            ("@: &square [2z 3z]", "@: square [2z 3z]"),
            ("@: &(* _ 2z)", "@: (* _ 2z)"),
            (
                "@@ (^? ! make) (^? ! operand \"left\" 8z, ^? ! operand \"right\" 3z)",
                "@@2 (^? ! make) (^? ! operand \"left\" 8z) (^? ! operand \"right\" 3z)",
            ),
        ],
        "([3 4], [4 9], [4 6])\nfunction\nleft\nright\n5\n",
    );
}

#[test]
fn tacit_and_monadic_pipelines_keep_explicit_force_and_first_failure() {
    compare(
        r#"
<< act
i(x:z): z := + x 1z
dbl(x:z): z := * x 2z
calc := dbl (i 3z)
begin(x:z): !z := ! =>
    notice := ! print "begin"
    + x 1z
finish(x:z): !z := ! =>
    notice := ! print "finish"
    * x 2z
later := @>> &finish (@>> &begin (act.pure 3z))
fail(x:z): z^s := ^0 "first"
bad(y:z): z^s := ^1 (// y 0z)
result := @>> &bad (@>> &fail (^1 3z))
!^ =>
    ! print (calc, result)
    ! print "force"
    ! print (! later)
"#,
        &[
            (
                "calc := dbl (i 3z)",
                "calc := |> =>\n    3z\n    i\n    dbl",
            ),
            (
                "later := @>> &finish (@>> &begin (act.pure 3z))",
                "later := |>> =>\n    act.pure 3z\n    begin\n    finish",
            ),
            (
                "result := @>> &bad (@>> &fail (^1 3z))",
                "result := |>> =>\n    ^1 3z\n    fail\n    bad",
            ),
        ],
        "(8, err first)\nforce\nbegin\nfinish\n8\n",
    );
}

#[test]
fn dense_forma_axes_and_record_updates_preserve_shape_order_and_originals() {
    compare(
        r#"
<< arr
<< rec
a : array[z | 2 3] := #* [2n 3n] [1z 2z 3z 4z 5z 6z]
cols := arr.fold 1n &+ 0z a
rows := arr.rank 1n &# a
p := arr.axes [2n 1n] a
slot := 9z
source := .{ inner := .{ value := 2z, flag := 1b }, slot := slot }
path : lens[.{inner: .{value:z, flag:b}, slot:z}, z] := rec.then (rec.path &.inner) (rec.path &.value)
changed := rec.over path &(+ _ 5z) source
selected := .value (.inner changed)
!^ =>
    ! print (#. a, ,. cols, ,. rows, ,. p)
    ! print (selected, source, changed)
"#,
        &[
            (
                "a : array[z | 2 3] := #* [2n 3n] [1z 2z 3z 4z 5z 6z]",
                "a : [|z | 2 3] := [| [1z 2z 3z] [4z 5z 6z] ]",
            ),
            ("arr.fold 1n &+ 0z a", "+/[1] a"),
            ("arr.rank 1n &# a", "@:[1] # a"),
            ("arr.axes [2n 1n] a", "|:[2 1] a"),
            ("slot := slot }", "slot }"),
            ("rec.over path &(+ _ 5z) source", ".@ .inner.value (+ _ 5z) source"),
            (".value (.inner changed)", ".inner.value changed"),
        ],
        "([2 3], [5 7 9], [3 3], [1 4 2 5 3 6])\n(7, {inner := {value := 2; flag := 1b}; slot := 9}, {inner := {value := 7; flag := 1b}; slot := 9})\n",
    );
}

#[test]
fn shared_keys_and_grouped_reductions_preserve_duplicates_and_first_occurrence() {
    compare(
        r#"
<< df
row :: {key:s, amount:z}
lhs : #row := #[row {key := "b", amount := 1z} row {key := "a", amount := 2z} row {key := "b", amount := 3z}]
rhs := #[.{key := "b", label := "x"} .{key := "b", label := "y"} .{key := "a", label := "z"}]
joined := *= &.key &.key lhs rhs
summary(key:s, items:#row) := .{summary := +/ (.amount items)}
groups := .summary (df.agg &.key &summary lhs)
!^ =>
    ! print (@: &.1.amount joined, @: &.2.label joined)
    ! print groups
"#,
        &[
            ("*= &.key &.key lhs rhs", "*=: .key lhs rhs"),
            (
                ".summary (df.agg &.key &summary lhs)",
                ".summary (=:/ .key (+/ .amount) lhs)",
            ),
        ],
        "([1 1 2 3 3], [x y z x y])\n[4 2]\n",
    );
}

#[test]
fn stream_and_query_symbols_keep_demand_and_materialization_boundaries() {
    compare(
        r#"
<< stream
<< query
row :: {slot:n, live:b, label:s}
bad(x:n):n := // 10n x
ok(x:n):b := > x 2n
fatal(x:row):b := = (// 1n (.slot x)) 1n
left := stream.from [1n 3n 4n]
right := stream.map &bad (stream.from [0n])
gated := stream.take 2n (stream.concat (stream.filter &ok left) right)
dropped := stream.take 0n right
stable : #row := #[
    row {slot := 2n, live := 1b, label := "a"}
    row {slot := 2n, live := 1b, label := "b"}
    row {slot := 1n, live := 1b, label := "c"}
    row {slot := 0n, live := 0b, label := "skip"}
]
plan := query.sort &.slot 0b (query.filter &.live (query.from stable))
unforced := query.filter &fatal (query.from stable)
!^ =>
    ! print (stream.collect gated, stream.collect gated, stream.collect dropped)
    ! print .label (query.run plan)
"#,
        &[
            (
                "stream.take 2n (stream.concat (stream.filter &ok left) right)",
                "[: 2n (+: (?: ok left) right)",
            ),
            ("stream.take 0n right", "[: 0n right"),
            (
                "query.filter &fatal (query.from stable)",
                "?: fatal (query.from stable)",
            ),
            (
                "query.sort &.slot 0b (query.filter &.live (query.from stable))",
                ">: .slot (?: .live (query.from stable))",
            ),
        ],
        "([3 4], [3 4], [])\n[c a b]\n",
    );
}

#[test]
fn compact_lifting_keeps_cartesian_order_and_composed_action_short_circuit() {
    compare(
        r#"
<< seq
<< actres
product := seq.lift2 &- [10z 20z] [1z 2z]
left : !(z^s) := ! =>
    notice := ! print "left"
    ^0 "first"
right : !(z^s) := ! =>
    notice := ! print "right"
    ^0 "second"
a : actres[s,z] := actres.wrap left
b : actres[s,z] := actres.wrap right
suspended := @:: (@: &+ a) b
!^ =>
    ! print product
    ! print "force"
    ! print (! (actres.unwrap suspended))
"#,
        &[
            ("seq.lift2 &-", "@::2 -"),
            (
                "a : actres[s,z] := actres.wrap left",
                "a : !<z^s> := !< left",
            ),
            (
                "b : actres[s,z] := actres.wrap right",
                "b : !<z^s> := !< right",
            ),
            ("@:: (@: &+ a) b", "@::2 + a b"),
            ("! (actres.unwrap suspended)", "! suspended"),
        ],
        "[9 8 19 18]\nforce\nleft\nerr first\n",
    );
}

#[test]
fn compact_module_exports_and_inferred_instances_keep_imported_evidence() {
    let body = r#"
<< "./library.flx" : h
inc(x:z):z := + x 1z
!^ =>
    ! print h.reveal (@: inc (h.boxed 3z))
    ! print h.walk &(?1 _) [1z 2z]
"#;
    let legacy = r#"
<< "math" : m
>> (box, reveal, walk)
box[~a] ::
    | boxed ~a
remap(f: ~a -> ~b, x: box[~a]): box[~b] := ?= x =>
    boxed v : boxed (@ f v)
reveal(x:box[z]):z := ?= x =>
    boxed v : v
functor box ::
    map := &remap
walk/2 : (~a -> ~m[~b]) -> ~t[~a] -> ~m[~t[~b]] | traversable ~t, traversal ~m => @>/
"#;
    let compact = legacy
        .replace("<< \"math\" : m", "<< math : m")
        .replace(">> (box, reveal, walk)", ">> box reveal walk")
        .replace(
            "functor box ::\n    map := &remap",
            "instance box ::\n    @: := remap",
        )
        .replace("traversable ~t, traversal ~m", "_");
    let fixture = Fixture::canonical(body);
    for library in [legacy, &compact] {
        fixture.write("library.flx", library);
        fixture.accepts("", "4\n?1 [1 2]\n");
    }
}

#[test]
fn axis_bounds_diagnostics_match_the_qualified_operation_under_both_policies() {
    let base = r#"
<< arr
a := #* [1n 1n] [1z]
result := arr.fold 3n &+ 0z a
!^ =>
    ! print result
"#;
    let symbolic = base.replace("arr.fold 3n &+ 0z a", "+/[3] a");
    for source in [base, &symbolic] {
        for optimize in [false, true] {
            let error = run_source_with_options(
                source,
                RuntimeOptions {
                    optimize,
                    ..Default::default()
                },
            )
            .expect_err("axis 3 is outside rank 2");
            let diagnostic = error.structured().expect("structured runtime failure");
            assert_eq!(
                diagnostic.category,
                flux_lang::diagnostic::Category::RuntimeDomain
            );
            assert_eq!(
                diagnostic.message,
                "array axis must be within the one-based rank"
            );
        }
    }
}
