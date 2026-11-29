use super::fixture::{rejects, Fixture};
use flux_lang::{hir_eval, parser, semantic, ResourcePolicy, RuntimeOptions};

fn output(source: &str, expected: &str) {
    Fixture::canonical(source).accepts("", expected);
    let program = parser::parse_with_syntax(source, parser::SyntaxPolicy::Canonical).unwrap();
    let prepared = semantic::prepare(
        &program,
        semantic::Mode::Script,
        semantic::Policy::TypedOnly,
    )
    .expect("checked derived operation");
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..Default::default()
        };
        assert_eq!(
            hir_eval::run_with_options(prepared.hir().unwrap(), options)
                .unwrap()
                .stdout,
            expected
        );
    }
}

#[test]
fn derived_join_flattens_one_layer_and_preserves_the_selected_failure() {
    output(
        r#"
<< "res" : result
<< "seq"

nested : (z^s)^s := ^1 (^0 "inner")
outer : (z^s)^s := ^0 "outer"
good : (z^s)^s := ^1 (^1 4z)
flatten : ((z^s)^s) -> (z^s) := &result.join
flat : [[z]] -> [z] => seq.join

!^ =>
    ! print (result.join nested, @ flatten outer, result.join good)
    ! print (flat [[1z 2z] [] [3z]], seq.join [[4z] [5z]])
"#,
        "(err inner, err outer, ok 4)\n([1 2 3], [4 5])\n",
    );
}

#[test]
fn lift2_handles_aliases_tacit_callbacks_residuals_and_cartesian_order() {
    output(
        r#"
<< "opt" : option
<< "res"
<< "seq" : lists

minus(a:z, b:z):z := - a b
optional : ?z -> ?z -> ?z => option.lift2 minus $1 $2
none : ?z := ?0
faila : z^s := ^0 "left"
failb : z^s := ^0 "right"
good : z^s := ^1 4z
lift : (z->z->z) -> [z] -> [z] -> [z] := &lists.lift2
subtract_two := @ (@ lift &minus) [10z 20z]

!^ =>
    ! print (optional (?1 9z) (?1 5z), optional none (?1 5z))
    ! print (res.lift2 &minus faila failb, res.lift2 &minus good failb)
    ! print (@ subtract_two [1z 2z], lists.lift2 &minus [3z] [])
"#,
        "(?1 4, ?0)\n(err left, err right)\n([9 8 19 18], [])\n",
    );
}

#[test]
fn derived_action_plans_defer_force_and_replay_in_order() {
    output(
        r#"
<< "act" : action

left : !z := ! =>
    notice := ! print "left"
    10z

right : !z := ! =>
    notice := ! print "right"
    3z

nested : !(!z) := ! =>
    notice := ! print "outer"
    right

flatten : !(!z) -> !z := &action.join
lifted := action.lift2 &- left right
joined := @ flatten nested

!^ =>
    ! print "start"
    ! print (! lifted)
    ! print (! joined)
    ! print (! lifted)
"#,
        "start\nleft\nright\n7\nouter\nright\n3\nleft\nright\n7\n",
    );
}

#[test]
fn derived_operators_do_not_coerce_contexts_or_mix_error_types() {
    rejects(
        r#"<<"res";
v : (z^s)^z := ^1 (^1 4z);
bad := res.join v;"#,
        &["unify"],
    );
    rejects(
        r#"<<"act";
v : !z := act.pure 5z;
bad := act.join v;"#,
        &["unify"],
    );
}

#[test]
fn applicative_derivation_runs_left_callback_before_an_empty_right_context() {
    let source = r#"
<< "opt"

fallback(a:z):z -> z := \b -> + a b
stage(a:z):z -> z := fallback (// a 0z)
none : ?z := ?0

!^ =>
    ! print (opt.lift2 &stage (?1 1z) none)
"#;
    let program = parser::parse_with_syntax(source, parser::SyntaxPolicy::Canonical).unwrap();
    let prepared = semantic::prepare(
        &program,
        semantic::Mode::Script,
        semantic::Policy::TypedOnly,
    )
    .expect("checked derived operation");
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..Default::default()
        };
        let err = hir_eval::run_with_options(prepared.hir().unwrap(), options)
            .expect_err("strict first callback stage");
        assert!(err.to_string().contains("division by zero"), "{err}");
    }
}

#[test]
fn derived_sequence_algorithms_obey_collection_admission() {
    let source = r#"
<< "seq"
cartesian := seq.lift2 &+ [1z 2z] [3z 4z]
"#;
    let joined = r#"
<< "seq"
result := seq.join [[1z 2z] [3z 4z]]
"#;
    for optimize in [false, true] {
        for source in [source, joined] {
            let err = flux_lang::run_source_with_options(
                source,
                RuntimeOptions {
                    optimize,
                    resources: ResourcePolicy {
                        max_elements: 3,
                        ..Default::default()
                    },
                },
            )
            .unwrap_err();
            assert!(
                err.message.contains("output exceeds the collection limit"),
                "{err}"
            );
        }
    }
}
