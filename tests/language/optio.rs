use super::fixture::{rejects_canonical, Fixture};
use crate::support::{canonical_flux, configure_execution};

#[test]
fn optional_utilities_work_directly_as_values_or_partial_applications() {
    let source = r#"
<< "opt" : option

none : ?z := ?0
present := ?1 7z
fallback(unit: ()): ?z := ?1 9z
missing(unit: ()): s := "missing"
found(item: z): s := "found"
positive : z -> b => > . 0z
filter : ?z -> ?z => option.filter positive
fold : ?z -> s => option.fold missing found
or_value := &option.or_else
or_partial := @ or_value &fallback
join_ref : ?(?z) -> ?z := &option.join
zip_ref := &option.zip
guard_ref := &option.guard
!^ =>
    ! print (option.or_else &fallback none, @ or_partial present, @ or_partial none)
    ! print (filter present, filter none, filter (?1 -3z))
    ! print (fold none, fold present, option.fold &missing &found present)
    ! print (@ join_ref (?1 present), @ join_ref (?1 none))
    ! print (option.zip present (?1 "x"), @@ zip_ref (present, none))
    ! print (@ guard_ref 1b, option.guard 0b)
"#;
    let expected = concat!(
        "(?1 9, ?1 7, ?1 9)\n",
        "(?1 7, ?0, ?0)\n",
        "(missing, found, found)\n",
        "(?1 7, ?0)\n",
        "(?1 (7, x), ?0)\n",
        "(?1 (), ?0)\n",
    );
    let fixture = Fixture::canonical(source);
    fixture.accepts("", expected);
    for generic in [false, true] {
        let mut command = canonical_flux();
        configure_execution(&mut command, generic, &[]);
        let output = command
            .current_dir(fixture.path())
            .args(["run-hir", "main.flx"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, expected.as_bytes());
    }
}

#[test]
fn only_the_selected_callback_runs_and_nested_actions_remain_suspended() {
    Fixture::canonical(
        r#"
<< "opt"

missing_callback(unit: ()): z := // 11z 0z
present_callback(value: z): z := // 22z 0z
filter_callback(value: z): b := > (// 33z 0z) value
alternative(unit: ()): ?z := ?1 (// 44z 0z)
good_absent(unit: ()): z := 10z
good_present(value: z): z := + value 1z
none : ?z := ?0
present := ?1 7z
action(unit: ()): ?(!(()^ioerr)) := ?1 (print "must stay suspended")
action_none : ?(!(()^ioerr)) := ?0
!^ =>
    ! print (opt.or_else &alternative present, opt.filter &filter_callback none)
    ! print (opt.fold &missing_callback &good_present present)
    ! print (opt.fold &good_absent &present_callback none)
    ! print (?+ (opt.or_else &action action_none))
"#,
    )
    .accepts("", "(?1 7, ?0)\n8\n10\n1b\n");
}

#[test]
fn optional_choice_and_elimination_reject_wrong_callback_signatures() {
    for body in [
        r#"bad := opt.or_else (\(x:z) -> ?1 x) (?1 2z)"#,
        r#"bad := opt.filter (\(x:z) -> x) (?1 2z)"#,
        r#"bad := opt.fold (\(u:()) -> "no") (\(x:z) -> x) (?1 2z)"#,
        r#"bad := opt.join (?1 2z)"#,
        r#"bad := opt.guard 2z"#,
    ] {
        rejects_canonical(&format!("<< \"opt\"\n\n{body}"), &["unify"]);
    }
}

#[test]
fn choice_defers_invocation_but_not_construction_and_keeps_operand_order() {
    let source = r#"
<< "opt"

fallback(u: ()): ?z := ?1 10z
choose(n: z): () -> ?z := &fallback
!^ =>
    ! print (opt.or_else (choose (// 123z 0z)) (?1 (// 789z 0z)))
"#;
    let parsed = flux_lang::parser::parse(source).unwrap();
    let prepared = flux_lang::semantic::prepare(
        &parsed,
        flux_lang::semantic::Mode::Script,
        flux_lang::semantic::Policy::TypedOnly,
    )
    .unwrap();
    for optimize in [false, true] {
        let options = flux_lang::RuntimeOptions {
            optimize,
            ..Default::default()
        };
        let error =
            flux_lang::hir_eval::run_with_options(prepared.hir().unwrap(), options).unwrap_err();
        let diagnostic = error.structured().unwrap();
        assert!(diagnostic.message.contains("zero"), "{error:?}");
        assert_eq!(diagnostic.primary.start, source.find("(// 123z").unwrap());
    }
}
