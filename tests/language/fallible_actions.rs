use super::fixture::{rejects, Fixture};
use crate::support::{flux, piped_output, TempDir};
use std::fs;

#[test]
fn implicit_unit_suspends_and_reuses_actions() {
    Fixture::new(
        r#"
a := !^ =>
    ! print "run"
empty:!(()^()) := !^ =>
    ()
!^ =>
    ! a
    ! a
    ^= ! empty =>
        _ : ()
    ! (! =>
        ()
    )
    ! print "done"
"#,
    )
    .accepts("", "run\nrun\ndone\n");
}

#[test]
fn constructing_an_action_does_not_execute_it_and_keeps_explicit_results() {
    Fixture::new(
        r#"
a := (!^ =>
    ! print "not run"
)
r := (!^ =>
    2z
)
!^ =>
    stored := ! r
    ! print stored
    ! print "done"
"#,
    )
    .accepts("", "ok 2\ndone\n");
}

#[test]
fn explicit_values_and_unconstrained_unit_error() {
    Fixture::new(
        r#"
empty := !^ =>
    ()
readtext:!(s^ioerr) := !^ =>
    "text"
r := !^ =>
    ^= ! empty =>
        _ : ()
    ()
!^ =>
    ! print (^= ! readtext =>
        _ : "bad"
    )
    ! print (^= ! r =>
        _ : ()
    )
"#,
    )
    .accepts("", "text\n()\n");
}

#[test]
fn terminal_result_is_not_automatically_flattened() {
    Fixture::new(
        r#"
a:!((z^())^()) := (!^ =>
    value := ! (!^ =>
        7z
    )
    value
)
!^ =>
    nested := ! a
    ! print nested
"#,
    )
    .accepts("", "ok ok 7\n");
}

#[test]
fn explicit_exit_code_is_preserved() {
    let fixture = Fixture::new("!^ =>\n    ! print \"ok\"\n    7n");
    for mode in ["", "run-hir"] {
        let output = fixture.cli(mode, "");
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(output.stdout, b"ok\n");
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn first_failure_stops_execution_and_keeps_prior_output() {
    let fixture = Fixture::new(
        r#"
bad ::
    | failed
f:!(()^bad) := (!^ =>
    ^: failed
)
!^ =>
    (^= ! print "before" =>
        _ : ^: failed
    )
    ! f
    (^= ! print "after" =>
        _ : ^: failed
    )
"#,
    );
    for mode in ["", "run-hir"] {
        let output = fixture.cli(mode, "");
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stdout, b"before\n");
        assert!(String::from_utf8_lossy(&output.stderr).contains("failed"));
    }
}

#[test]
fn non_unit_success_cannot_be_discarded() {
    rejects(
        r#"<< "io"
!^ =>
    ! io.read "notes.txt""#,
        &["non-unit success", "bind"],
    );
    rejects(
        "!^ =>\n    ! (! =>\n        4z\n    )",
        &["standalone execution", "bind"],
    );
}

#[test]
fn nested_ordinary_actions_do_not_inherit_automatic_propagation() {
    rejects(
        r#"a := (!^ =>
    ! (! =>
        ! print "no"
        ()
    )
)"#,
        &["result-valued statement would discard"],
    );
}

#[test]
fn error_mismatch_requires_explicit_conversion() {
    rejects(
        r#"bad ::
    | failed
f:!(()^bad) := (!^ =>
    ^: failed
)
!^ =>
    ! print "not run"
    ! f"#,
        &["ioerr", "bad"],
    );
}

#[test]
fn formatter_and_repl_keep_the_combined_opener() {
    let dir = TempDir::new("flux-action-layout");
    let file = dir.join("case.flx");
    fs::write(&file, "!^ =>\n    ! print \"formatted\"").unwrap();
    let fmt = flux().arg("fmt").arg(&file).output().unwrap();
    assert!(fmt.status.success());
    assert!(fmt.stdout.starts_with(b"!^ =>"));
    fs::write(&file, &fmt.stdout).unwrap();
    assert!(flux()
        .args(["fmt", "--check"])
        .arg(&file)
        .output()
        .unwrap()
        .status
        .success());
    let repl = crate::support::flux()
        .arg("run-hir")
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(repl.stdout, b"formatted\n");
    let output = piped_output(&mut flux(), b"!^ =>\n    ! print \"repl\"\n\n:quit\n");
    assert!(output.status.success());
    assert_eq!(output.stdout, b"repl\n");
    assert!(output.stderr.is_empty());
    rejects("! (^ =>\n    ()\n)", &["action execution"]);
}

#[test]
fn combined_actions_enforce_eager_initialization_and_keep_nested_boundaries() {
    let f = Fixture::new("!^ =>\n    x := value 0\n    y := 2\n    value(n) := y\n    ! print x");
    let o = f.cli("check", "");
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("initializer"));

    Fixture::new(
        r#"
bad ::
    | failed
a:!(()^bad) := (!^ =>
    ^: failed
)
!^ =>
    r := ! a
    (^= r =>
        failed : ()
    )
    ! print "recovered"
"#,
    )
    .accepts("", "recovered\n");
}

#[test]
fn default_only_after_contextual_error_constraints_have_resolved() {
    Fixture::new(
        r#"
a:!(()^ioerr) := !^ =>
    ! (!^ =>
        ()
    )
empty/1:()->!(()^~e) := \x -> (!^ =>
    ()
)
!^ =>
    ! a
    ! (!^ =>
        ()
    )
    ! (? 1b (!^ =>
        ()
    ) (!^ =>
        ! print "unreachable"
    ))
    value := ^= ! (!^ =>
        3z
    ) =>
        _ : 0z
    ! empty ()
    ! print value
"#,
    )
    .accepts("", "3\n");
}

#[test]
fn local_callable_constraints_and_closure_captures_precede_defaulting() {
    Fixture::new(
        r#"
wrap(cb) := !^ =>
    a := ? 1b (!^ =>
        ()
    ) cb
    ! a
s:!(()^ioerr) := wrap (!^ =>
    ! print "unused"
)
!^ =>
    aa(n) := ? 1b (!^ =>
        ()
    ) (bb n)
    bb(n) := !^ =>
        ! print n
    ! aa 1z
    ! s
    ! print "done"
"#,
    )
    .accepts("", "done\n");
}

const FINALIZATION: &str = include_str!("../../examples/modules/effects/finalization.flx");

fn finalization_fixture(source: &str) -> Fixture {
    let fixture = Fixture::canonical(source);
    fixture.write("finalization.flx", FINALIZATION);
    fixture
}

#[test]
fn structured_finalization_keeps_order_across_typed_outcomes_and_replay() {
    finalization_fixture(
        r#"<< "./finalization.flx" : fin
work(ok: b): !(z ^ s) := ! =>
    mark := ! print "work"
    ? ok (^1 19z) (^0 "primary")

cleanup(ok: b): !(() ^ z) := ! =>
    mark := ! print "cleanup"
    ? ok (^1 ()) (^0 11z)

one := fin.ensure (work 1b) (cleanup 1b)
two := fin.ensure (work 0b) (cleanup 1b)
three := fin.ensure (work 1b) (cleanup 0b)
four := fin.ensure (work 0b) (cleanup 0b)

!^ =>
    ! print "suspended"
    ! print (! one)
    ! print (! two)
    ! print (! three)
    ! print (! four)
    ! print (! four)
"#
        .trim_start(),
    )
    .accepts(
        "",
        concat!(
            "suspended\n",
            "work\ncleanup\nok 19\n",
            "work\ncleanup\nerr primary_failed primary\n",
            "work\ncleanup\nerr cleanup_failed 11\n",
            "work\ncleanup\nerr both_failed primary err 11\n",
            "work\ncleanup\nerr both_failed primary err 11\n",
        ),
    );
}

#[test]
fn conditional_finalization_leaves_success_alone_and_observes_the_original_error() {
    finalization_fixture(
        r#"<< "./finalization.flx" : fin
work(ok: b): !(z ^ s) := ! =>
    mark := ! print "work"
    ? ok (^1 19z) (^0 "primary")

cleanup(error: s): !(() ^ z) := ! =>
    mark := ! print ("handler", error)
    ^0 11z

one := fin.on_error &cleanup (work 1b)
two := fin.on_error &cleanup (work 0b)

!^ =>
    ! print "suspended"
    ! print (! one)
    ! print (! two)
"#
        .trim_start(),
    )
    .accepts(
        "",
        "suspended\nwork\nok 19\nwork\n(handler, primary)\nerr both_failed primary err 11\n",
    );
}

#[test]
fn finalization_retains_primary_and_cleanup_failure_origins() {
    let base = r#"<< "./finalization.flx" : fin
primary(ok: b): !(z ^ s) := ! =>
    ? ok (^1 19z) (^0 "primary-origin")
cleanup : !(() ^ z) := ! =>
    ^0 12z
"#;
    for (primary, origin, expected) in [
        ("0b", "main.flx:3:", "both_failed primary-origin err 12"),
        ("1b", "main.flx:5:", "cleanup_failed 12"),
    ] {
        let fixture = finalization_fixture(&format!(
            "{base}!^ =>\n    value := ^? (! (fin.ensure (primary {primary}) cleanup))\n    ()\n"
        ));
        for mode in ["", "run-hir"] {
            let output = fixture.cli(mode, "");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{mode}");
            assert!(
                stderr.contains(origin) && stderr.contains(expected),
                "{stderr}"
            );
        }
    }
    let fixture = finalization_fixture(&format!(
        "{base}<< \"res\"\n!^ =>\n    ^= (res.map (\\ unused -> ()) (! (fin.ensure (primary 0b) cleanup))) =>\n        fin.both_failed _ secondary : ^? secondary\n        _ : ()\n"
    ));
    for mode in ["", "run-hir"] {
        let output = fixture.cli(mode, "");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{mode}");
        assert!(
            stderr.contains("main.flx:5:")
                && stderr.contains("uncaught operational failure: z: 12"),
            "{stderr}"
        );
    }
}

#[test]
fn fatal_diagnostics_bypass_user_finalization_and_do_not_become_typed_failures() {
    for (primary, cleanup, expected) in [
        ("bad_primary", "plain_cleanup", "before\n"),
        ("typed_primary", "bad_cleanup", "primary\nbefore\n"),
    ] {
        let fixture = finalization_fixture(&format!(
            r#"<< "./finalization.flx" : fin

bad_primary : !(z ^ s) := ! =>
    mark := ! print "before"
    ^1 (// 1z 0z)

typed_primary : !(z ^ s) := ! =>
    mark := ! print "primary"
    ^0 "typed"

plain_cleanup : !(() ^ z) := ! =>
    mark := ! print "cleanup"
    ^1 ()

bad_cleanup : !(() ^ z) := ! =>
    mark := ! print "before"
    ^0 (// 1z 0z)

!^ =>
    ! print (! (fin.ensure {primary} {cleanup}))
"#
        ));
        for mode in ["", "run-hir"] {
            let output = fixture.cli(mode, "");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{mode}");
            assert_eq!(output.stdout, expected.as_bytes(), "{stderr}");
            assert!(
                stderr.contains("division by zero")
                    && !stderr.contains("uncaught operational failure"),
                "{stderr}"
            );
        }
    }
}

fn retry_fixture(source: &str) -> Fixture {
    let fixture = Fixture::canonical(source);
    fixture.write(
        "retry.flx",
        include_str!("../../examples/modules/effects/retry.flx"),
    );
    fixture
}

#[test]
fn retry_is_bounded_replayable_and_constructs_attempts_only_while_forced() {
    retry_fixture(
        r#"<< "./retry.flx" : rt
again(error: n): b := 1b
make(index: n): !(n ^ n) := ! =>
    ? (< index 1000n) (^0 index) (^1 index)
delayed(index: n): !(z ^ n) :=
    broken := // 1z 0z
    ! =>
        ^1 broken
failed : !(n ^ n) := ! =>
    ^0 7n
constructed := rt.retry 2n &again &delayed
looped := rt.retry 999n &again &make
!^ =>
    ! print "constructed"
    ! print (! looped)
    ! print (! looped)
    ! print (! (rt.replay 1n &again failed))
"#,
    )
    .accepts("", "constructed\nok 1000\nok 1000\nerr 7\n");
}

#[test]
fn retry_preserves_fatal_failure_and_compensation_does_not_follow_it() {
    let fixture = retry_fixture(
        r#"<< "./retry.flx" : rt
again(error: s): b := 1b
attempt(index: n): !(z ^ s) := ! =>
    mark := ! print "once"
    ^1 (// 1z 0z)
cleanup : !(() ^ z) := ! =>
    mark := ! print "must not run"
    ^1 ()
!^ =>
    ! print (! (rt.compensate [cleanup] (rt.retry 4n &again &attempt)))
"#,
    );
    for mode in ["", "run-hir"] {
        let output = fixture.cli(mode, "");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{mode}");
        assert_eq!(output.stdout, b"once\n", "{mode}: {stderr}");
        assert!(
            stderr.contains("division by zero") && !stderr.contains("uncaught operational failure"),
            "{mode}: {stderr}"
        );
    }
}

#[test]
fn retry_preserves_the_original_typed_error_span_on_exhaustion() {
    let fixture = retry_fixture(
        r#"<< "./retry.flx" : rt
again(error: n): b := 1b
attempt(index: n): !(z ^ n) := ! =>
    ^0 index
!^ =>
    value := ^? (! (rt.retry 1n &again &attempt))
    ()
"#,
    );
    for mode in ["", "run-hir"] {
        let output = fixture.cli(mode, "");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{mode}");
        assert!(
            stderr.contains("main.flx:4:") && stderr.contains("uncaught operational failure: n: 2"),
            "{mode}: {stderr}"
        );
    }
}

fn bracket_fixture(source: &str) -> Fixture {
    let fixture = finalization_fixture(source);
    fixture.write(
        "bracket.flx",
        include_str!("../../examples/modules/effects/bracket.flx"),
    );
    fixture
}

#[test]
fn bracket_is_suspended_and_replays_acquisition_use_and_release_in_order() {
    bracket_fixture(
        r#"<< "./bracket.flx" : scope

acquire(ok: b): !(z ^ s) := ! =>
    mark := ! print "acquire"
    ? ok (^1 7z) (^0 "acquire failed")

consume(ok: b, token: z): !(z ^ z) := ! =>
    mark := ! print ("use", token)
    ? ok (^1 (+ token 2z)) (^0 token)

release(ok: b, token: z): !(() ^ b) := ! =>
    mark := ! print ("release", token)
    ? ok (^1 ()) (^0 0b)

one := scope.bracket (acquire 0b) (@ &consume 1b) (@ &release 1b)
two := scope.bracket (acquire 1b) (@ &consume 1b) (@ &release 1b)
three := scope.bracket (acquire 1b) (@ &consume 0b) (@ &release 1b)
four := scope.bracket (acquire 1b) (@ &consume 1b) (@ &release 0b)
five := scope.bracket (acquire 1b) (@ &consume 0b) (@ &release 0b)

!^ =>
    ! print "suspended"
    ! print (! one)
    ! print (! two)
    ! print (! three)
    ! print (! four)
    ! print (! five)
    ! print (! five)
"#,
    )
    .accepts(
        "",
        concat!(
            "suspended\n",
            "acquire\nerr acquisition_failed acquire failed\n",
            "acquire\n(use, 7)\n(release, 7)\nok 9\n",
            "acquire\n(use, 7)\n(release, 7)\nerr after_acquisition primary_failed 7\n",
            "acquire\n(use, 7)\n(release, 7)\nerr after_acquisition cleanup_failed 0b\n",
            "acquire\n(use, 7)\n(release, 7)\nerr after_acquisition both_failed 7 err 0b\n",
            "acquire\n(use, 7)\n(release, 7)\nerr after_acquisition both_failed 7 err 0b\n",
        ),
    );
}

#[test]
fn bracket_retains_the_acquiring_or_using_origin() {
    let base = r#"<< "./bracket.flx" : scope
acquire(ok: b): !(z ^ s) := ! =>
    ? ok (^1 7z) (^0 "acquire-origin")
consume(token: z): !(z ^ z) := ! =>
    ^0 token
release(token: z): !(() ^ b) := ! =>
    ^0 0b
"#;
    for (ok, origin, expected) in [
        ("0b", "main.flx:3:", "acquisition_failed acquire-origin"),
        (
            "1b",
            "main.flx:5:",
            "after_acquisition both_failed 7 err 0b",
        ),
    ] {
        let fixture = bracket_fixture(&format!(
            "{base}!^ =>\n    value := ^? (! (scope.bracket (acquire {ok}) &consume &release))\n    ()\n"
        ));
        for mode in ["", "run-hir"] {
            let output = fixture.cli(mode, "");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{mode}");
            assert!(
                stderr.contains(origin) && stderr.contains(expected),
                "{stderr}"
            );
        }
    }
}

#[test]
fn bracket_skips_callbacks_after_fatal_control_and_defers_the_release_factory() {
    for (acquire, consume, release, origin, stdout) in [
        (
            "bad_acquire",
            "consume",
            "release",
            "main.flx:4:",
            "acquire\n",
        ),
        (
            "good_acquire",
            "bad_consume",
            "bad_release_factory",
            "main.flx:16:",
            "acquire\nuse\n",
        ),
        (
            "good_acquire",
            "consume",
            "bad_release_factory",
            "main.flx:23:",
            "acquire\nuse\n",
        ),
    ] {
        let fixture = bracket_fixture(&format!(
            r#"<< "./bracket.flx" : scope
bad_acquire : !(z ^ s) := ! =>
    mark := ! print "acquire"
    ^1 (// 3z 0z)
good_acquire : !(z ^ s) := ! =>
    mark := ! print "acquire"
    ^1 7z

consume(token: z): !(z ^ z) := ! =>
    mark := ! print "use"
    ^1 token

bad_consume(token: z): !(z ^ z) := ! =>
    mark := ! print "use"

    ^1 (// token 0z)

release(token: z): !(() ^ b) := ! =>
    mark := ! print "release"
    ^1 ()

bad_release_factory(token: z): !(() ^ b) :=
    quotient := // token 0z
    release quotient

!^ =>
    ! print (! (scope.bracket {acquire} &{consume} &{release}))
"#
        ));
        for mode in ["", "run-hir"] {
            let output = fixture.cli(mode, "");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{mode}");
            assert_eq!(output.stdout, stdout.as_bytes(), "{stderr}");
            assert!(
                stderr.contains(origin) && stderr.contains("division by zero"),
                "{stderr}"
            );
            assert!(!stderr.contains("uncaught operational failure"), "{stderr}");
        }
    }
}
