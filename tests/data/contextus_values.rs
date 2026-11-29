use super::specialised_arrays::{equivalent, equivalent_canonical, Outcome};
use flux_lang::{
    diagnostic::Category,
    hir_eval, parser,
    semantic::{prepare, Mode, Policy},
    RuntimeOptions,
};

#[test]
fn applications_use_checked_curried_types_and_named_list_cartesian_order() {
    equivalent(
        r#"
<< "opt"
<< "res"
<< "seq"
inc(x:z):z := + x 1z
ten(x:z):z := * x 10z
odd(x:z):[z] := ? (= (% x 2z) 0z) [] [x -: x]
show(x:z):!(()^ioerr) := print x
of:?(z->z) := ?1 &inc
no_value:?z := ?0
rf:(z->z)^s := ^1 &inc
rv:z^s := ^1 4z
ap:?(z->z)->?z->?z := &opt.ap
add_opt := @ ap of
rapply:((z->z)^s)->(z^s)->(z^s) := &res.ap
!^ =>
    ! print (opt.ap of (?1 3z), @ add_opt no_value, @@ rapply (rf,rv))
    ! print (seq.ap [&inc &ten] [2z 3z], seq.bind &odd [1z 2z 3z])
    ! print (# (seq.ap [&show] [10z 11z]), seq.ap [&inc] [])
"#,
        Outcome::Ok("(?1 4, ?0, ok 5)\n([3 4 20 30], [1 -1 3 -3])\n(2, [])\n"),
        &[],
    );
}

#[test]
fn polymorphic_apply_and_returned_closures_keep_checked_instance_evidence() {
    equivalent(
        r#"
<< "opt"
<< "seq"
gen(f:?(~a->~b),x:?~a):?~b := opt.ap f x
good(x:z):z := + x 1z
cap(x:z):z->z := \ y -> + x y
first(x:z):?(z->z) := opt.ap (?1 &cap) (?1 x)
!^ =>
    ! print (gen (?1 &good) (?1 10z), seq.ap [&-:] [2q 3q])
    ! print @ (?! first 12z) 30z
"#,
        Outcome::Ok("(?1 11, [-2 -3])\n42\n"),
        &[],
    );
}

#[test]
fn traversal_stops_at_first_absence_or_failure_and_empty_inputs_do_not_invoke() {
    equivalent(
        r#"
<< "opt"
<< "res"
<< "seq"
choose(x:z):?z := ? (= x 0z) ?0 (?1 (// 20z (- x 2z)))
checked(x:z):z^s := ? (= x 0z) (^0 "first") (^1 (// 20z (- x 2z)))
fail(z:z):[z] := [// z 0z]
oempty:[?z] := []
empty:[z] := []
!^ =>
    ! print (opt.collect [?1 1z ?1 2z], opt.collect [?1 1z ?0 ?1 2z], opt.collect oempty)
    ! print (opt.traverse &choose [0z 2z], res.traverse &checked [0z 2z])
    ! print (opt.traverse &choose empty, res.traverse &checked empty, seq.bind &fail empty)
"#,
        Outcome::Ok("(?1 [1 2], ?0, ?1 [])\n(?0, err first)\n(?1 [], ok [], [])\n"),
        &[],
    );
}

#[test]
fn bimap_invokes_only_selected_payload_callback() {
    equivalent(
        r#"
<< "res"
inc(x:z):z := + x 1z
fail_ok(x:z):z := // x 0z
fail_err(x:s):n := // (# x) 0n
size(x:s):n := # x
ok:z^s := ^1 5z
bad:z^s := ^0 "abc"
!^ =>
    ! print (res.bimap &inc &fail_err ok, res.bimap &fail_ok &size bad)
"#,
        Outcome::Ok("(ok 6, err 3)\n"),
        &[],
    );
}

#[test]
fn collect_is_still_strict_in_the_operand_sequence() {
    equivalent(
        r#"
<< "opt"
!^ =>
    ! print opt.collect [?0 (?1 (// 1z 0z))]
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["division by zero"],
        },
        &[],
    );
}

#[test]
fn cartesian_and_incremental_append_deny_cumulative_output() {
    let limit = &[("FLUX_MAX_ELEMENTS", "3")];
    for source in [
        r#"
<< "seq"
bad(x:z):z := // x 0z
!^ =>
    ! print seq.ap [&bad &bad] [2z 3z]
"#,
        r#"
<< "seq"
both(x:z):[z] := [x -: x]
!^ =>
    ! print seq.bind &both [2z 3z]
"#,
    ] {
        equivalent(
            source,
            Outcome::Fault {
                stdout: "",
                diagnostic: &["output exceeds the collection limit"],
            },
            limit,
        );
    }
}

#[test]
fn cartesian_memory_denial_precedes_callbacks_and_work_is_separate() {
    let functions = ["&bad"; 16].join(" ");
    let arguments = ["1z"; 16].join(" ");
    let source = format!(
        r#"
<< "seq"
bad(x:z):z := // x 0z
!^ =>
    ! print seq.ap [{functions}] [{arguments}]
"#,
    );
    equivalent(
        &source,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["tracked runtime memory limit exceeded"],
        },
        &[("FLUX_MAX_MEMORY", "2048")],
    );

    let functions = functions.replace("&bad", "&inc");
    let source = format!(
        r#"
<< "seq"
inc(x:z):z := + x 1z
!^ =>
    ! print seq.ap [{functions}] [{arguments}]
"#,
    );
    equivalent(
        &source,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["prototype execution limit exhausted"],
        },
        &[("FLUX_MAX_WORK", "100")],
    );
}

#[test]
fn sequence_product_limits_are_checked_before_expanding_rows() {
    let product = ["[1z 2z]"; 14].join(" ");
    let source = format!("!^ =>\n    ! print # (@// [{product}])\n");
    for (limit, value, diagnostic) in [
        (
            "FLUX_MAX_ELEMENTS",
            "1000",
            "output exceeds the collection limit",
        ),
        (
            "FLUX_MAX_MEMORY",
            "65536",
            "tracked runtime memory limit exceeded",
        ),
        (
            "FLUX_MAX_WORK",
            "1000",
            "prototype execution limit exhausted",
        ),
    ] {
        equivalent_canonical(
            &source,
            Outcome::Fault {
                stdout: "",
                diagnostic: &[diagnostic],
            },
            &[(limit, value)],
        );
    }
}

#[test]
fn sequence_product_applies_strict_collect_and_left_to_right_traverse() {
    equivalent_canonical(
        r#"
<< "seq"

expand(x:z):[z] := ? (= x 0z) [] [x -: x]

!^ =>
    ! print (@// [[1z 2z] [1z 2z] [1z 2z] []], seq.traverse &expand [1z 2z 3z 0z])
"#,
        Outcome::Ok("([], [])\n"),
        &[("FLUX_MAX_ELEMENTS", "4")],
    );

    // Collect does not itself invoke callbacks but its operand is strict:
    // a fatal expression in a later row runs before it can see an empty row.
    equivalent_canonical(
        "!^ =>\n    ! print @// [[] [// 1z 0z]]\n",
        Outcome::Fault {
            stdout: "",
            diagnostic: &["division by zero"],
        },
        &[],
    );

    // Traversal visits reached callbacks before final cardinality admission;
    // the already large prefix never masks the first callback diagnostic.
    equivalent_canonical(
        r#"
<< "seq"

expand(x:z):[z] := [x (// 1z x)]

!^ =>
    ! print seq.traverse &expand [1z 1z 1z 0z]
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["division by zero"],
        },
        &[("FLUX_MAX_ELEMENTS", "4")],
    );
}

#[test]
fn apply_and_bimap_preserve_the_original_failure_origin_and_propagations() {
    let sources = [
        (
            r#"
<< "res"
function:(z->z)^s := ^0 "first"
argument:z^s := ^0 "second"
!^ =>
    unused := ^? res.ap function argument
    ()
"#,
            "first",
            1,
        ),
        (
            r#"
<< "res"
inc(x:z):z := + x 1z
size(x:s):n := # x
original:z^s := ^0 "four"
carried:z^s := ^ =>
    ^? original
!^ =>
    unused := ^? res.bimap &inc &size carried
    ()
"#,
            "n: 4",
            2,
        ),
        (
            r#"
<< "res"
pick(x:z):z^s := ? (= x 0z) (^0 "first callback") (^1 (// x 0z))
!^ =>
    unused := ^? res.traverse &pick [0z 2z]
    ()
"#,
            "first callback",
            1,
        ),
    ];
    for (source, payload, propagations) in sources {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
        let hir = prepared.hir().unwrap();
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..Default::default()
            };
            let error = hir_eval::run_with_options(hir, options).unwrap_err();
            let diagnostic = error.structured().unwrap();
            assert_eq!(diagnostic.category, Category::RuntimeOperational);
            let origin = source.find("(^0").or_else(|| source.find("^0")).unwrap();
            assert_eq!(diagnostic.primary.start, origin);
            let expected = source.match_indices("^?").map(|(at, _)| at);
            assert!(diagnostic
                .related
                .iter()
                .map(|related| related.span.start)
                .eq(expected));
            assert!(diagnostic.message.contains(payload), "{error}");
            assert_eq!(diagnostic.related.len(), propagations);
        }
    }
}
