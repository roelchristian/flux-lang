//! Root effect rows name whole plain Action parameters, not structural parts.
use super::fixture::{rejects_canonical, Fixture};
use flux_lang::{
    diagnostic::Category,
    parser,
    semantic::{prepare, Mode, Policy},
};

const ROW_CALLABLES: &str = r#"
pass(plan:!{~e} z): !{~e} z := plan
total(a:!{~left} z, b:!{~right} z): !{~right,~left} z := @::2 + a b
"#;

#[test]
fn effect_row_formals_must_bind_a_distinct_whole_plain_action_row() {
    for (source, diagnostic) in [
        (
            "f(p:!{~e, ~f} z): !{~e} z := p\n",
            "exactly one whole effect row variable",
        ),
        (
            "f(p:!{file_read, ~e} z): !{~e} z := p\n",
            "plain !{~row} with no fixed capabilities",
        ),
        (
            "f(p:!{~e}<?z>): !{~e}<?z> := p\n",
            "plain !{~row} with no fixed capabilities",
        ),
        (
            "f(p:!{~e} z, q:!{~e} z): !{~e} z := p\n",
            "bound by more than one action parameter",
        ),
        (
            "f(p:!{} z): !{} z := p\n",
            "only on an outer root declaration result",
        ),
    ] {
        rejects_canonical(source, &[diagnostic]);
    }
}

#[test]
fn effect_row_returns_must_name_bound_rows_at_an_explicit_root_boundary() {
    for (source, diagnostic) in [
        (
            "f(p:!{~e} z): !{~f} z := p\n",
            "unbound action effect row variable ~f",
        ),
        (
            "f(p:!z): !{~e} z := p\n",
            "unbound action effect row variable ~e",
        ),
        (
            "f(p:!{~e} z): !z := p\n",
            "require an explicitly annotated Action result",
        ),
        (
            "f(p:!{~e} z) := p\n",
            "require an explicitly annotated Action result",
        ),
        (
            "f(p:(!{~e} z, z)): !z := ! =>\n    1z\n",
            "action effect row variables require checked row elaboration",
        ),
        (
            "f(x:z): !z := ! =>\n    loc(p:!{~e} z): !{~e} z := p\n    x\n",
            "action effect row variables require checked row elaboration",
        ),
    ] {
        rejects_canonical(source, &[diagnostic]);
    }
}

#[test]
fn known_linked_calls_instantiate_each_effect_row_independently() {
    let f = Fixture::canonical(
        r#"
<< "act"
<< "./rows.flx" : r
number : !{} z := r.pass (act.pure 7z)
quiet : !{} z := r.total (act.pure 3z) number
talking : !{console_output} z := ! =>
    logged := ! print "from the plan"
    2z
left : !{console_output} z := r.total talking number
right : !{console_output} z := r.total number (r.pass talking)
!^ =>
    ! print "built"
    ! print (! quiet)
    ! print (! left)
    ! print (! right)
"#,
    );
    f.write("rows.flx", &format!(">> (pass, total)\n{ROW_CALLABLES}"));
    f.accepts("", "built\n10\nfrom the plan\n9\nfrom the plan\n9\n");
    let interface = flux_lang::interface_path(f.path().join("rows.flx")).unwrap();
    for (name, labels) in [("pass", &["~e"][..]), ("total", &["~left", "~right"])] {
        let member = interface
            .exports
            .iter()
            .find(|member| member.member.name == name)
            .unwrap();
        assert_eq!(member.action_effects.as_ref().unwrap(), labels);
    }
}

#[test]
fn inferred_plain_action_never_discharges_a_closed_claim() {
    let source = format!("{ROW_CALLABLES}\nopaque(plan:!z): !{{}} z := pass plan\n",);
    require_hir_rejection(&source, "cannot prove the closed effect requirements");
}

#[test]
fn independent_hir_validation_rejects_omitted_rows_and_fixed_capabilities() {
    for included in ["~left", "~right"] {
        let source =
            format!("bad(a:!{{~left}} z,b:!{{~right}} z): !{{{included}}} z := @::2 + a b\n",);
        require_hir_rejection(&source, "not listed");
    }
    let source = r#"
bad(plan:!{~e} z): !{~e} z := ! =>
    logged := ! print "queued body"
    ! plan
"#;
    require_hir_rejection(source, "not listed");
}

fn require_hir_rejection(source: &str, diagnostic: &str) {
    let parsed = parser::parse(source).expect("well-formed action effect syntax");
    let error = prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap_err();
    assert_eq!(
        error.structured().unwrap().category,
        Category::InvalidHir,
        "{source}\n{error:?}",
    );
    assert!(error.message.contains(diagnostic), "{source}\n{error:?}");
    rejects_canonical(source, &[diagnostic]);
}

#[test]
fn quantified_requirements_cross_known_acyclic_root_calls() {
    Fixture::canonical(
        r#"
<< "act"
pass(plan: !{~e} z): !{~e} z := plan
relay(plan: !{~f} z): !{~f} z := pass plan
pending : !{} z := relay (act.pure 42z)
!^ =>
    ! print (! pending)
"#,
    )
    .accepts("", "42\n");
}

#[test]
fn checked_interfaces_identify_effect_variables_by_direct_parameter_position() {
    let fixture = super::fixture::Fixture::canonical(
        r#"
<< "act"
>> (both, quiet, loose)
both(left:!{~e} z, middle:z, right:!{~f} z): !{~f, ~e} z := ! =>
    a := ! left
    b := ! right
    + (+ a middle) b
quiet : !{} z := act.pure 1z
loose : !z := act.pure 2z
"#,
    );
    let interface = flux_lang::interface_path(fixture.path().join("main.flx")).unwrap();
    for export in interface.exports {
        match export.member.name.as_str() {
            "both" => {
                assert_eq!(
                    export.action_effect_parameters,
                    [(1, "e".to_owned()), (3, "f".to_owned())],
                );
                assert_eq!(export.action_effects.unwrap(), ["~e", "~f"]);
            }
            "quiet" => {
                assert!(export.action_effect_parameters.is_empty());
                assert_eq!(export.action_effects, Some(vec![]));
            }
            "loose" => {
                assert!(export.action_effect_parameters.is_empty());
                assert!(export.action_effects.is_none());
            }
            other => panic!("unexpected export {other}"),
        }
    }
}
