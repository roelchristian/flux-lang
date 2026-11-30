use super::fixture::{rejects_canonical, Fixture};

#[test]
fn closed_bounds_are_checked_and_visible_in_linked_interfaces() {
    let fixture = Fixture::canonical(
        r#"
<< "./actions.flx" : acts
!^ =>
    ^? ! (acts.say "hello")
    ! print (! acts.pure_arg)
"#,
    );
    fixture.write(
        "actions.flx",
        r#"
<< "act"
>> (say, pure_arg, loose)
say(text:s): !{console_output} (()^ioerr) := print text
pure_arg : !{} z := act.pure 42z
loose : !(()^ioerr) := print "not forced"
"#,
    );
    fixture.accepts("", "hello\n42\n");
    let api = flux_lang::interface_path(fixture.path().join("actions.flx")).unwrap();
    let bound = |name: &str| {
        api.exports
            .iter()
            .find(|export| export.member.name == name)
            .unwrap()
            .action_effects
            .clone()
    };
    assert_eq!(bound("say"), Some(vec!["console_output".into()]));
    assert_eq!(bound("pure_arg"), Some(vec![]));
    assert_eq!(bound("loose"), None);
}

#[test]
fn no_closed_claim_is_accepted_for_missing_or_unknown_evidence() {
    for (source, diagnostic) in [
        ("oops : !{} (()^ioerr) := print \"denied\"\n", "not listed"),
        (
            "oops(x: !(()^ioerr)): !{console_output} (()^ioerr) := x\n",
            "cannot prove the closed effect requirements",
        ),
        (
            "oops : !{network} (()^ioerr) := print \"hello\"\n",
            "unknown host capability `network`",
        ),
        (
            "oops : !{console_output,console_output} (()^ioerr) := print \"hello\"\n",
            "duplicate host capability",
        ),
        (
            "oops(x: !{} z): !z := x\n",
            "only on an outer root declaration result",
        ),
        (
            "<< \"act\"\noops : !(!{} z) := act.pure (act.pure 1z)\n",
            "only on an outer root declaration result",
        ),
        (
            "oops : !() := ! =>\n    p : !{console_output} (()^ioerr) := print \"no\"\n    ()\n",
            "only on an outer root declaration result",
        ),
    ] {
        rejects_canonical(source, &[diagnostic]);
    }
}

#[test]
fn known_bind_forces_callback_action_but_map_does_not() {
    Fixture::canonical(
        r#"
<< "act"
say(text:s): !(()^ioerr) := print text
first := act.pure "composed"
pending : !{console_output} (()^ioerr) := |>> =>
    first
    say
map_only : !{} (!(()^ioerr)) := @: &say (act.pure "unforced")
!^ =>
    ^? ! pending
    ignored := ! map_only
    ! print "done"
"#,
    )
    .accepts("", "composed\ndone\n");
}

#[test]
fn interface_does_not_publish_unverified_effects() {
    let f = Fixture::canonical(">> plan\nplan : !{} (()^ioerr) := print \"not proved\"\n");
    let err = flux_lang::interface_path(f.path().join("main.flx")).unwrap_err();
    assert!(err.to_string().contains("not listed"), "{err}");
}

const COMPOSED: &str = r#"
<< "act"
>> (stopped, failed, nested)
next_opt(x:z): !{console_output}<?z> := !< (! =>
    notice := ! print "optional callback must not run"
    ?1 x
)
next_res(x:z): !{console_output}<z^s> := !< (! =>
    notice := ! print "result callback must not run"
    ^1 x
)
absent : !{}<?z> := !< (act.pure ?0)
failure : !{}<z^s> := !< (act.pure (^0 "kept"))
stopped : !{console_output}<?z> := @>> next_opt absent
failed : !{console_output}<z^s> := @>> next_res failure
nested : !{}<(!(()^ioerr))^s> := !< (act.pure (^1 (print "returned suspension must not run")))
!^ =>
    ignored := ! nested
    ! print (! stopped)
    ! print (! failed)
"#;

#[test]
fn composed_bounds_preserve_short_circuit_and_one_force() {
    let fixture = Fixture::canonical(COMPOSED);
    fixture.accepts("", "?0\nerr kept\n");
    let iface = flux_lang::interface_path(fixture.path().join("main.flx")).unwrap();
    for (name, expected) in [
        ("stopped", vec!["console_output".to_owned()]),
        ("failed", vec!["console_output".to_owned()]),
        ("nested", vec![]),
    ] {
        let exported = iface
            .exports
            .iter()
            .find(|e| e.member.name == name)
            .unwrap();
        assert_eq!(exported.action_effects.as_ref(), Some(&expected), "{name}");
    }
}

#[test]
fn composed_bounds_remain_conservative_and_do_not_erase_the_action_kind() {
    for (valid, invalid) in [
        ("stopped : !{console_output}<?z>", "stopped : !{}<?z>"),
        ("failed : !{console_output}<z^s>", "failed : !{}<z^s>"),
    ] {
        rejects_canonical(&COMPOSED.replace(valid, invalid), &["not listed"]);
    }
    for source in [
        "<< \"act\"\nbad : !{}<z^s> := act.pure (^1 1z)\n",
        "<< \"act\"\nbad : !{} (?z) := !< (act.pure (?1 1z))\n",
        "bad : !{}<z> := ! =>\n    1z\n",
        "bad(x: !{}<?z>): !<?z> := x\n",
    ] {
        assert!(flux_lang::check_source(source).is_err(), "{source}");
    }
}
