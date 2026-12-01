use super::fixture::Fixture;
use crate::support::flux;
use std::{
    fs,
    io::Write,
    process::Stdio,
    time::{Duration, Instant},
};

fn equivalent(layout: &str, explicit: &str, input: &str, expected: &str) {
    for source in [explicit, layout] {
        Fixture::new(source).accepts(input, expected);
    }
}

#[test]
fn local_scopes_forward_calls_and_prefix_continuations_match_explicit_forms() {
    equivalent(
        r#"result :=
    +
        * 2z 3z
        * 4z 5z

work(x:z):z :=
    before := later 2z
    later(n:z):z := + n x
    after := =>
        offset := 3z
        + x offset
    + before after

!^ =>
    ! print (result,work 7z)
"#,
        r#"result := + (* 2z 3z) (* 4z 5z)
work(x:z):z := (=>
    before := later 2z
    later(n:z):z := + n x
    after := (=>
        offset := 3z
        + x offset
    )
    + before after
)
!^ =>
    ! print (result,work 7z)
"#,
        "",
        "(26, 19)\n",
    );
}

#[test]
fn nominal_definitions_and_nested_match_and_guard_arms_preserve_binding() {
    equivalent(
        r#"reading ::
    amount : z
    valid : b

sample[~a] ::
    | plain ~a
    | measured reading

read(t:sample[z]):z := ?= t =>
    plain n : =>
        bump := 2z
        + n bump
    measured r : ? =>
        .valid r : .amount r
        _ : 0z

converted(x:q):z :=
    ?=
        ?1 : z x =>
            ?0 : 0z
            ?1 n : n

!^ =>
    a := plain 5z
    b := measured reading { amount := 9z, valid := 1b }
    c := measured reading { amount := 6z, valid := 0b }
    ! print (read a,read b,read c,converted 12q)
"#,
        r#"reading :: { amount:z, valid:b }
sample[~a] ::
    | plain ~a
    | measured reading
read(t:sample[z]):z := (?= t =>
    plain n : (=>
        bump := 2z
        + n bump
    )
    measured r : (? =>
        .valid r : .amount r
        _ : 0z
    )
)
converted(x:q):z := (?= ?1 : z x =>
    ?0 : 0z
    ?1 n : n
)
!^ =>
    a := plain 5z
    b := measured reading { amount := 9z, valid := 1b }
    c := measured reading { amount := 6z, valid := 0b }
    ! print (read a,read b,read c,converted 12q)
"#,
        "",
        "(7, 9, 0, 12)\n",
    );
}

#[test]
fn nested_pipeline_stages_and_comments_do_not_split_prefix_arguments() {
    equivalent(
        r#"total := | =>
    .. 1z 5z
    | =>
        $
        * $ $

    -- Finish the filter before starting the next stage.
    ?:
        (> . 5z)
        $
    +/ $

!^ =>
    ! print total
"#,
        r#"total := (| =>
    .. 1z 5z
    (| =>
        $
        * $ $
    )
    ?: (> . 5z) $
    +/ $
)
!^ =>
    ! print total
"#,
        "",
        "50\n",
    );
}

#[test]
fn unary_and_nary_tacit_layout_preserve_direct_and_first_class_calls() {
    equivalent(
        r#"sq/1:z->z := & =>
    @*
        *
        .
        .

fourth:z->z := & =>
    @. sq sq

diff/2:z->z->z := &2: =>
    @* - $2 $1

cube/1 := &(* . sq)

!^ =>
    ! print (sq 5z,@ fourth 3z,diff 10z 3z,cube 3z)
"#,
        r#"sq/1:z->z := (& =>
    @* * . .
)
fourth:z->z := (& =>
    @. sq sq
)
diff/2:z->z->z := (&2: =>
    @* - $2 $1
)
cube/1 := (& =>
    * . sq
)
!^ =>
    ! print (sq 5z,@ fourth 3z,diff 10z 3z,cube 3z)
"#,
        "",
        "(25, 81, -7, 27)\n",
    );
}

#[test]
fn suspended_and_fallible_blocks_preserve_effect_order() {
    equivalent(
        r#"<< "io"

read := ! =>
    ^ =>
        value := ^? ! io.readln
        ?! value

deferred:!!(()^ioerr) := ! =>
    !^ =>
        ! print "deferred"

!^ =>
    ! print "before"
    first := ^? ! read
    second := ^? ! io.readln
    ! print (first,second)
    a := ! deferred
    ! print "still suspended"
    ! a
"#,
        r#"<< "io"
read := (! =>
    (^ =>
        value := ^? ! io.readln
        ?! value
    )
)
deferred:!!(()^ioerr) := (! =>
    (!^ =>
        ! print "deferred"
    )
)
!^ =>
    ! print "before"
    first := ^? ! read
    second := ^? ! io.readln
    ! print (first,second)
    a := ! deferred
    ! print "still suspended"
    ! a
"#,
        "left\nright\n",
        "before\n(left, ?1 right)\nstill suspended\ndeferred\n",
    );
}

#[test]
fn propagation_keeps_the_first_effect_but_skips_later_ones() {
    let explicit = r#"problem ::
    | failed
stop:!(()^problem) := (!^ =>
    ^: failed
)
!^ =>
    (^= ! print "before" =>
        _ : ^: failed
    )
    ! stop
    (^= ! print "after" =>
        _ : ^: failed
    )
"#;
    let layout = r#"problem ::
    | failed
stop:!(()^problem) := !^ =>
    ^: failed
!^ =>
    ^= ! print "before" =>
        _ : ^: failed
    ! stop
    (^= ! print "after" =>
        _ : ^: failed
    )
"#;
    for (source, origin) in [(explicit, "main.flx:4:5:"), (layout, "main.flx:4:5:")] {
        let fixture = Fixture::new(source);
        let checked = fixture.cli("check", "");
        assert!(
            checked.status.success() && checked.stdout.is_empty(),
            "{}",
            String::from_utf8_lossy(&checked.stderr)
        );
        for mode in ["", "run-hir"] {
            let out = fixture.cli(mode, "");
            let error = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(1), "{mode}: {error}");
            assert_eq!(out.stdout, b"before\n", "{mode}: {error}");
            assert!(
                error.contains(origin) && error.contains("failed"),
                "{mode}: {error}"
            );
        }
    }
}

#[test]
fn grouped_and_offside_scopes_keep_prefix_token_boundaries() {
    equivalent(
        r#"x := =>
    a := 3z
    + a 2z
y := +:
    (.. 1z
         3z)
    [4z 5z]

z := =>
    inner := =>
        v := 9z
        v
    - inner x
!^ =>
    ! print (x,y,z,>= 4z 2z,= > 4z 2z 1b,"=> -- literal")
"#,
        r#"x := (=>
    a := 3z
    + a 2z
)
y := +: (.. 1z 3z) [4z 5z]
z := (=>
    inner := (=>
        v := 9z
        v
    )
    - inner x
)
!^ =>
    ! print (x,y,z,>= 4z 2z,= > 4z 2z 1b,"=> -- literal")
"#,
        "",
        "(5, [1 2 3 4 5], 4, 1b, 1b, => -- literal)\n",
    );
}

#[test]
fn source_module_interface_discovers_indented_tacit_callable_arity() {
    let fixture = Fixture::new(
        r#"<< "./ops.flx" : ops

!^ =>
    ! print (ops.pick 7z "unused",@@ &ops.pick ("kept",1b))
"#,
    );
    let authored = ">> (pick)\npick/2:~a->~b->~a := &2: =>\n    $1\n";
    for library in [
        ">> (pick)\npick/2:~a->~b->~a := (& =>\n    2: $1\n)".to_owned(),
        authored.to_owned(),
        authored.replace('\n', "\r\n"),
    ] {
        fixture.write("ops.flx", &library);
        fixture.accepts("", "(7, kept)\n");
        let output = flux()
            .current_dir(fixture.path())
            .args(["interface", "ops.flx"])
            .output()
            .unwrap();
        let interface = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success()
                && output.stderr.is_empty()
                && interface.contains("callable/2 pick"),
            "{interface}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn formatting_keeps_layout_comments_literals_and_expected_execution() {
    let fixture = Fixture::new(
        r#"sum(x:z):z := =>
    -- This => is just a comment.
    y := + x 3z
    + y 4z

!^ => -- trailing opener comment
    ! print ("=>",sum 1z)
"#,
    );
    fixture.accepts("", "(=>, 8)\n");
    let format = || {
        let out = flux()
            .current_dir(fixture.path())
            .args(["fmt", "main.flx"])
            .output()
            .unwrap();
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let canonical = format();
    assert!(canonical.contains("-- This => is just a comment."));
    assert!(canonical.contains("-- trailing opener comment"));
    assert!(canonical.contains(r#""=>""#));
    assert!(canonical.contains(":= =>") && canonical.contains("!^ =>"));
    fs::write(fixture.path().join("main.flx"), &canonical).unwrap();
    assert_eq!(format(), canonical);
    let checked = flux()
        .current_dir(fixture.path())
        .args(["fmt", "--check", "main.flx"])
        .output()
        .unwrap();
    assert!(
        checked.status.success() && checked.stdout.is_empty() && checked.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    fixture.accepts("", "(=>, 8)\n");
}

#[test]
fn malformed_layout_is_rejected_before_any_effect_executes() {
    for (source, diagnostic) in [
        (
            "logic(a,b:z):b := => a b 1b\n(!^ =>\n    ! print logic 4z 2z\n)",
            "indented body",
        ),
        (
            "n := =>\nnext := 2z\n",
            "main.flx:1:6: expected an indented body",
        ),
        ("n := =>\n    next := 2z\n", "requires a final expression"),
        ("n := | =>\n    1z\n", "expected"),
        (
            "n := | =>\n    1z\n  + $ 2z\n",
            "main.flx:3:3: inconsistent layout dedent",
        ),
        (
            "!^ =>\n\t! print \"tab margin\"\n",
            "main.flx:2:1: tabs are not allowed",
        ),
        (
            "!^ =>\n    ! print \"not run\"\n  ! print \"bad margin\"\n",
            "main.flx:3:3: inconsistent layout dedent",
        ),
    ] {
        let fixture = Fixture::new(source);
        for mode in ["check", "hir", "run-hir", ""] {
            let out = fixture.cli(mode, "");
            let error = String::from_utf8_lossy(&out.stderr);
            assert!(
                !out.status.success()
                    && out.stdout.is_empty()
                    && error.contains("main.flx:")
                    && error.contains(diagnostic),
                "{mode}: {error}\n{source}"
            );
        }
    }
}

#[test]
fn piped_repl_commits_an_indented_body_at_a_blank_line() {
    for (source, expected) in [
        (
            "n := | =>\n    1z\n    + $ 6z\n\n:type n\n:type =>\n    4z\n\nn\n:quit\n",
            "z\nz\n7 : z\n",
        ),
        ("!^ =>\n    ! print \"EOF commits\"", "EOF commits\n"),
        (
            "!^ =>\n    x := ^? ! io.readln\n    ! print x\n\npayload\n:quit\n",
            "?1 payload\n",
        ),
    ] {
        let mut child = flux()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= deadline {
                child.kill().unwrap();
                let _ = child.wait();
                panic!("REPL did not complete after stdin closed: {source:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.stdout, expected.as_bytes());
    }
}

#[test]
fn legacy_multiline_call_still_consumes_an_explicit_action_operand() {
    Fixture::new(
        r#"rev(x:z,y:!z):z := x
value := rev 2z
(! =>
    9z
)
!^ =>
    ! print value
"#,
    )
    .accepts("", "2\n");
}

#[test]
fn layout_item_boundaries_coexist_with_written_shape_separators() {
    equivalent(
        r#"<< "arr"
keep(x:array[z |  2]):array[z |  2] :=
    value := x
    value

words := [";" "unchanged"]
dimensions := arr.shape (keep form [2n] [7z 9z])
!^ =>
    ! print dimensions
    ! print words
"#,
        r#"<< "arr"
keep(x:array[z |  2]):array[z |  2] := (=>
    value := x
    value
)
words := [";" "unchanged"]
dimensions := arr.shape (keep form [2n] [7z 9z])
!^ =>
    ! print dimensions
    ! print words
"#,
        "",
        "[2]\n[; unchanged]\n",
    );
}

#[test]
fn offside_bodies_inside_authored_sequences_preserve_delimiter_nesting() {
    equivalent(
        r#"numbers := [
    =>
        a := 4z
        b := ? =>
            0b : 0z
            _ : 3z
        + a b
    =>
        c := 8z
        c
    9z
]
!^ =>
    ! print numbers
"#,
        r#"numbers := [(=>
    a := 4z
    b := (? =>
        0b : 0z
        _ : 3z
    )
    + a b
) (=>
    c := 8z
    c
) 9z]
!^ =>
    ! print numbers
"#,
        "",
        "[7 8 9]\n",
    );
}

#[test]
fn an_incomplete_prefix_cannot_consume_a_sibling_item() {
    let source = "x := [\n    =>\n        y := + 1z\n        9z\n]\n";
    let output = Fixture::new(source).cli("check", "");
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success(), "{error}");
    assert!(error.contains("main.flx:3:"), "{error}");
    assert!(error.contains("missing operand 2 of 2 for `+`"), "{error}");
    assert!(!error.contains('\0'), "{error}");
}
