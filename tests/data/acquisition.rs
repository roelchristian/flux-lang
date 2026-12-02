use super::script::Script;

fn fixture(source: &str) -> Script {
    let fixture = Script::canonical("composable-acquisition", "main.flx", source);
    fixture.write(
        "acquisition.flx",
        include_str!("../../examples/modules/effects/acquisition.flx"),
    );
    fixture
}

fn execute(fixture: &Script, expected: &str) {
    for generic in [false, true] {
        let mut command = fixture.command(Some("run-hir"));
        crate::support::configure_execution(&mut command, generic, &[]);
        let output = command.output().unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
        assert_eq!(output.stdout, expected.as_bytes());
    }
}

const THREE: &str = r#"<< "./acquisition.flx" : acq

open_outer(mode: n): !(z ^ s) := ! =>
    mark := ! print "open outer"
    ? (= mode 1n) (^0 "outer unavailable") (^1 4z)

open_middle(mode: n, outer: z): !(s ^ s) := ! =>
    mark := ! print ("open middle", outer)
    ? (= mode 2n) (^0 "middle unavailable") (^1 "middle")

open_leaf(mode: n, pair: (z, s)): !(b ^ s) := ! =>
    mark := ! print ("open leaf", .1 pair, .2 pair)
    ? (|| (= mode 3n) (= mode 9n)) (^0 "leaf unavailable") (^1 1b)

close_outer(mode: n, outer: z): !(() ^ s) := ! =>
    mark := ! print ("close outer", outer)
    ? (|| (= mode 7n) (>= mode 8n)) (^0 "outer close failed") (^1 ())

close_middle(mode: n, outer: z, middle: s): !(() ^ s) := ! =>
    mark := ! print ("close middle", outer, middle)
    ? (|| (= mode 6n) (>= mode 8n)) (^0 "middle close failed") (^1 ())

close_leaf(mode: n, pair: (z, s), leaf: b): !(() ^ s) := ! =>
    mark := ! print ("close leaf", .1 pair, .2 pair, leaf)
    ? (|| (= mode 5n) (= mode 8n)) (^0 "leaf close failed") (^1 ())

middle(mode: n, outer: z): acq.acquisition[(z, s), s, s] :=
    acq.map (\ token -> (outer, token))
        (acq.make (open_middle mode outer) (\ token -> close_middle mode outer token))

leaf(mode: n, pair: (z, s)): acq.acquisition[(z, s, b), s, s] :=
    acq.map (\ token -> (.1 pair, .2 pair, token))
        (acq.make (open_leaf mode pair) (\ token -> close_leaf mode pair token))

consume(mode: n, tokens: (z, s, b)): !(z ^ n) := ! =>
    mark := ! print ("use", .1 tokens, .2 tokens, .3 tokens)
    ? (|| (= mode 4n) (= mode 8n)) (^0 17n) (^1 11z)

plan(mode: n): !(z ^ acq.use_error[s, n, s]) :=
    outer := acq.make (open_outer mode) (\ token -> close_outer mode token)
    pair := acq.bind (\ token -> middle mode token) outer
    all := acq.bind (\ tokens -> leaf mode tokens) pair
    acq.using (\ tokens -> consume mode tokens) all
"#;

#[test]
fn heterogeneous_dependent_acquisitions_settle_every_typed_outcome_and_replay() {
    let mut source = format!("{THREE}\npending := plan 0n\n!^ =>\n    ! print \"constructed\"\n");
    for mode in 1..=9 {
        source.push_str(&format!("    ! print (! (plan {mode}n))\n"));
    }
    source.push_str("    ! print (! pending)\n    ! print (! pending)\n");
    let fixture = fixture(&source);
    fixture.check_hir();
    let opened = "open outer\n(open middle, 4)\n(open leaf, 4, middle)\n";
    let used_and_closed = "(use, 4, middle, 1b)\n(close leaf, 4, middle, 1b)\n(close middle, 4, middle)\n(close outer, 4)\n";
    let complete = format!("{opened}{used_and_closed}");
    execute(
        &fixture,
        &format!(
            "constructed\n\
             open outer\nerr open_failed acquisition_failed outer unavailable []\n\
             open outer\n(open middle, 4)\n(close outer, 4)\nerr open_failed acquisition_failed middle unavailable [ok ()]\n\
             {opened}(close middle, 4, middle)\n(close outer, 4)\nerr open_failed acquisition_failed leaf unavailable [ok () ok ()]\n\
             {complete}err use_failed 17 [ok () ok () ok ()]\n\
             {complete}err close_failed [err leaf close failed ok () ok ()]\n\
             {complete}err close_failed [ok () err middle close failed ok ()]\n\
             {complete}err close_failed [ok () ok () err outer close failed]\n\
             {complete}err use_failed 17 [err leaf close failed err middle close failed err outer close failed]\n\
             {opened}(close middle, 4, middle)\n(close outer, 4)\nerr open_failed acquisition_failed leaf unavailable [err middle close failed err outer close failed]\n\
             {complete}ok 11\n{complete}ok 11\n"
        ),
    );
}

#[test]
fn composed_acquisitions_do_not_nest_action_bridges() {
    let fixture = fixture(
        r#"<< "./acquisition.flx" : acq
open(index: z): !(z ^ s) := ! =>
    mark := ! print ("open", index)
    ^1 (- index 1z)
close(index: z): !(() ^ s) := ! =>
    mark := ! print ("close", + index 1z)
    ^1 ()
consume(token: z): !(z ^ n) := ! =>
    mark := ! print "use"
    ^1 token
nested(index: z): acq.acquisition[z, s, s] :=
    ? (= index 0z) (acq.pure 0z)
        (acq.bind &nested (acq.make (open index) &close))
pending := acq.using &consume (nested 32z)
!^ =>
    ! print "constructed"
    ! print (! pending)
"#,
    );
    let mut expected = String::from("constructed\n");
    for token in (1..=32).rev() {
        expected.push_str(&format!("(open, {token})\n"));
    }
    expected.push_str("use\n");
    for token in 1..=32 {
        expected.push_str(&format!("(close, {token})\n"));
    }
    expected.push_str("ok 0\n");
    execute(&fixture, &expected);
}

#[test]
fn resource_free_acquisitions_need_no_cleanup_and_replay_normally() {
    let fixture = fixture(
        r#"<< "./acquisition.flx" : acq
<< "act"
consume(token: n): !(n ^ z) := act.pure (^1 (+ token 1n))
reject(token: n): !(n ^ z) := act.pure (^0 17z)
good: !(n ^ acq.use_error[s, z, b]) := acq.using &consume (acq.pure 41n)
bad: !(n ^ acq.use_error[s, z, b]) := acq.using &reject (acq.pure 41n)
!^ =>
    ! print (! good)
    ! print (! good)
    ! print (! bad)
"#,
    );
    execute(&fixture, "ok 42\nok 42\nerr use_failed 17 []\n");
}

#[test]
fn a_composite_dependent_acquisition_unwinds_its_prefix_before_the_outer_scope() {
    let fixture = fixture(&format!(
        r#"{THREE}
inside(outer: z): acq.acquisition[(z, s, b), s, s] :=
    acq.bind (\ pair -> leaf 9n pair) (middle 9n outer)
all := acq.bind &inside (acq.make (open_outer 9n) (\ token -> close_outer 9n token))
!^ =>
    ! print (! (acq.using (\ tokens -> consume 9n tokens) all))
"#
    ));
    execute(
        &fixture,
        "open outer\n(open middle, 4)\n(open leaf, 4, middle)\n(close middle, 4, middle)\n(close outer, 4)\nerr open_failed acquisition_failed leaf unavailable [err middle close failed err outer close failed]\n",
    );
}

#[test]
fn original_primary_and_individual_cleanup_origins_survive_composition() {
    let definitions = r#"<< "./acquisition.flx" : acq
<< "act"
<< "res"
open(ok: b): !(z ^ s) := ! =>
    ? ok (^1 7z) (^0 "open-origin")
consume(ok: b, token: z): !(z ^ n) := ! =>
    ? ok (^1 token) (^0 17n)
close(token: z): !(() ^ s) := ! =>
    ^0 "close-origin"
close_outer(token: ()): !(() ^ s) := ! =>
    ^0 "outer-close-origin"
first: acq.acquisition[(), s, s] := acq.make (act.pure (^1 ())) &close_outer
plan(open_ok: b, use_ok: b): !(z ^ acq.use_error[s, n, s]) :=
    both := acq.bind (\ unused -> acq.make (open open_ok) &close) first
    acq.using (@ &consume use_ok) both
"#;
    for (open_ok, use_ok, line, payload) in [
        (
            "0b",
            "1b",
            5,
            "open_failed acquisition_failed open-origin [err outer-close-origin]",
        ),
        (
            "1b",
            "0b",
            7,
            "use_failed 17 [err close-origin err outer-close-origin]",
        ),
        (
            "1b",
            "1b",
            9,
            "close_failed [err close-origin err outer-close-origin]",
        ),
    ] {
        let source =
            format!("{definitions}!^ =>\n    value := ^? (! (plan {open_ok} {use_ok}))\n    ()\n");
        let fixture = fixture(&source);
        for generic in [false, true] {
            let mut command = fixture.command(Some("run-hir"));
            crate::support::configure_execution(&mut command, generic, &[]);
            let output = command.output().unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{output:?}");
            assert!(
                stderr.contains(&format!("main.flx:{line}:")) && stderr.contains(payload),
                "{stderr}"
            );
        }
    }
    for (index, line, payload) in [(1, 9, "close-origin"), (2, 11, "outer-close-origin")] {
        let fixture = fixture(&format!(
            r#"{definitions}!^ =>
    ^= (res.map (\ unused -> ()) (! (plan 1b 0b))) =>
        acq.use_failed _ outcomes : ^? (?! (.: {index}n outcomes))
        _ : ()
"#
        ));
        for generic in [false, true] {
            let mut command = fixture.command(Some("run-hir"));
            crate::support::configure_execution(&mut command, generic, &[]);
            let output = command.output().unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{output:?}");
            assert!(
                stderr.contains(&format!("main.flx:{line}:"))
                    && stderr.contains(&format!("uncaught operational failure: s: {payload}")),
                "{stderr}"
            );
        }
    }
}

#[test]
fn fatal_control_skips_remaining_factories_and_cleanup_is_constructed_only_after_use() {
    let definitions = r#"<< "./acquisition.flx" : acq
<< "act"
open(ok: b): !(z ^ s) := ! =>
    mark := ! print "open"
    ? ok (^1 7z) (^0 "unavailable")
consume(token: z): !(z ^ n) := ! =>
    mark := ! print "use"
    ^1 token
bad_consume(token: z): !(z ^ n) := ! =>
    mark := ! print "use"
    ^1 (// token 0z)
close(token: z): !(() ^ s) := ! =>
    mark := ! print "close"
    ^1 ()
bad_close_factory(token: z): !(() ^ s) :=
    bad := // token 0z
    close bad
bad_close(token: z): !(() ^ s) := ! =>
    mark := ! print "bad close"
    bad := // token 0z
    ^1 ()
bad_next(token: z): acq.acquisition[z, s, s] :=
    bad := // token 0z
    acq.make (open 1b) &close
first := acq.make (open 1b) &close
"#;
    for (expression, expected, fault) in [
        (
            "acq.using &consume (acq.make (open 0b) &bad_close_factory)",
            "constructed\nopen\nerr open_failed acquisition_failed unavailable []\n",
            false,
        ),
        (
            "acq.using &bad_consume (acq.make (open 1b) &bad_close_factory)",
            "constructed\nopen\nuse\n",
            true,
        ),
        (
            "acq.using &consume (acq.make (open 1b) &bad_close_factory)",
            "constructed\nopen\nuse\n",
            true,
        ),
        (
            "acq.using &consume (acq.bind &bad_next first)",
            "constructed\nopen\n",
            true,
        ),
        (
            "acq.using &consume (acq.bind (\\ unused -> acq.make (open 1b) &bad_close) first)",
            "constructed\nopen\nopen\nuse\nbad close\n",
            true,
        ),
    ] {
        let fixture = fixture(&format!(
            "{definitions}pending := {expression}\n!^ =>\n    ! print \"constructed\"\n    ! print (! pending)\n"
        ));
        for generic in [false, true] {
            let mut command = fixture.command(Some("run-hir"));
            crate::support::configure_execution(&mut command, generic, &[]);
            let output = command.output().unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.stdout, expected.as_bytes(), "{stderr}");
            if fault {
                assert!(!output.status.success(), "{output:?}");
                assert!(stderr.contains("division by zero"), "{stderr}");
                assert!(!stderr.contains("uncaught operational failure"), "{stderr}");
            } else {
                assert!(output.status.success() && stderr.is_empty(), "{output:?}");
            }
        }
    }
}

#[test]
fn changing_acquisition_or_cleanup_error_domains_requires_explicit_conversion() {
    for (acquire_error, cleanup_error) in [("n", "s"), ("s", "n")] {
        let source = format!(
            r#"<< "./acquisition.flx" : acq
<< "act"
close_s(token: z): !(() ^ s) := act.pure (^1 ())
close_next(token: z): !(() ^ {cleanup_error}) := act.pure (^1 ())
first: acq.acquisition[z, s, s] := acq.make (act.pure (^1 7z)) &close_s
next(token: z): acq.acquisition[z, {acquire_error}, {cleanup_error}] :=
    acq.make (act.pure (^1 token)) &close_next
bad := acq.bind &next first
!^ =>
    ()
"#
        );
        let fixture = fixture(&source);
        let output = fixture.run(Some("check"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{output:?}");
        assert!(
            stderr.contains("E0200")
                && stderr.contains("cannot unify s with n")
                && stderr.contains(&format!(
                    "expected: acquisition[z,{acquire_error},{cleanup_error}]"
                ))
                && stderr.contains("actual: acquisition[z,s,s]"),
            "{stderr}"
        );
    }
}
