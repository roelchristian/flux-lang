//! Checked calls, first-class witnesses, and bounded text concatenation.
use super::fixture::Fixture;
use crate::support::{configure_execution, script_command, script_output};
use std::process::Output;

fn executions(source: &str, limits: &[(&str, &str)], mut expect: impl FnMut(Output)) {
    let fixture = Fixture::new(source);
    let checked = script_output(fixture.path(), ["--canonical-syntax", "check"], "main.flx");
    assert!(checked.status.success(), "{checked:?}");
    for mode in [None, Some("run-hir")] {
        for generic in [false, true] {
            let mut cli = script_command(
                fixture.path(),
                ["--canonical-syntax"].into_iter().chain(mode),
                "main.flx",
            );
            configure_execution(&mut cli, generic, limits);
            expect(cli.output().unwrap());
        }
    }
}

#[test]
fn string_monoid_uses_checked_callables_and_an_empty_string_identity() {
    let source = r#"plain : s := + (+ "hello" " world") (+/ [])
empty : [s] := []
zero : s := +/ []
add : s -> s -> s := &+
join : [s] -> s := &+/
left := @ add "re"
append : s -> s => + . "!"
concat : [s] -> s => +/
join2 : [s] -> ?s := &(@/ +)
reals : [r] := [1e16r 1r -1e16r]
!^ =>
    ! print plain
    ! print (zero, +/ empty, @@ add ("a", "b"), @ left "ference")
    ! print (@ join ["x" "" "y"], concat ["y" "z"], append "ok")
    ! print (@ join2 ["L" "R"], @[] 2n &+/ ["a" "b" "c"])
    ! print (# (+ "\u{E9}" "e\u{301}"), == (+ "" "\u{E9}") "e\u{301}")
    ! print (+ 2n 4n, +/ [3z 4z], +/ reals)
"#;
    executions(source, &[], |out| {
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(
            out.stdout,
            b"hello world\n(, , ab, reference)\n(xy, yz, ok!)\n(?1 LR, [ab bc])\n(3, 0b)\n(6, 7, 0)\n"
        );
    });
}

#[test]
fn strings_do_not_coerce_or_lift_pointwise() {
    for rejected in [
        r#"+ 1z "x""#,
        r#"+ 'a' "b""#,
        r#"+ ["a"] ["b"]"#,
        r#"+ ["a"] "b""#,
        r#"+ (#* [1n] ["a"]) "b""#,
        r#"+/ (#* [1n] ["a"])"#,
        r#"+/ ["a" 1z]"#,
        r#"*/ ["a" "b"]"#,
    ] {
        let fixture = Fixture::new(&format!("bad := {rejected}\n"));
        let checked = script_output(fixture.path(), ["--canonical-syntax", "check"], "main.flx");
        let stderr = String::from_utf8_lossy(&checked.stderr);
        assert!(
            !checked.status.success() && stderr.contains("E0200"),
            "{rejected}: {stderr}"
        );
    }
}

#[test]
fn output_cap_and_live_memory_are_admitted_before_concatenation() {
    let long = "x".repeat(1024);
    let large = format!(
        r#"piece := "{long}"
each(i: z): s := piece
parts := @: &each (.. 1z 9000z)
!^ =>
    ! print "before"
    ! print # (+/ parts)
"#
    );
    let small = format!(
        r#"piece := "{long}"
!^ =>
    ! print "before"
    ! print # (+ piece piece)
"#
    );
    for (source, caps, reason) in [
        (
            &large,
            vec![],
            "concatenation result exceeds the text limit",
        ),
        (
            &small,
            vec![("FLUX_MAX_MEMORY", "3000")],
            "tracked runtime memory limit",
        ),
        (
            &small,
            vec![("FLUX_MAX_WORK", "30")],
            "execution limit exhausted",
        ),
    ] {
        executions(source, &caps, |out| {
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success() && stderr.contains(reason), "{stderr}");
            assert_eq!(out.stdout, b"before\n", "{stderr}");
        });
    }
}
