use super::fixture::Fixture;
use crate::support::{canonical_flux, configure_execution, flux};
use std::process::Output;

fn run(fixture: &Fixture, canonical: bool, mode: &str, generic: bool) -> Output {
    let mut command = if canonical { canonical_flux() } else { flux() };
    configure_execution(&mut command, generic, &[]);
    command
        .current_dir(fixture.path())
        .arg(mode)
        .arg("main.flx")
        .output()
        .unwrap()
}

fn accepts(fixture: &Fixture, expected: &[u8]) {
    for generic in [false, true] {
        let output = run(fixture, true, "run-hir", generic);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, expected);
        assert!(output.stderr.is_empty(), "{output:?}");
    }
}

#[test]
fn existing_contextual_operators_can_construct_reusable_anonymous_functions() {
    let fixture = Fixture::new(
        r#"<< "opt" : option

sq => * . .
next(x: z): ?z := ?1 (+ x 1z)
map := &(@: sq)
predicate := &(?: (> . 0z))
window := &(@[] 3n +/)
fold := &(/: + 0z)
scan := &(\: + 0z)
context := &(@>> next)
traverse := &(@>/ next)
callback := &sq
aliased := &(option.map callback)
compat := @ @@ &@>[] (3n, &+/) [1z 2z 3z 4z]

!^ =>
    ! print (@ map [2z -3z 4z], @ predicate [-4z 5z 0z 8z], @ window [1z 2z 3z 4z])
    ! print (@ fold [1z 2z 3z], @ scan [1z 2z 3z], @ context (?1 5z))
    ! print (@ traverse [1z 4z], @ aliased (?1 8z), compat)
"#,
    );
    accepts(
        &fixture,
        b"([4 9 16], [5 8], [6 9])\n(6, [0 1 3 6], ?1 6)\n(?1 [2 5], ?1 64, [6 9])\n",
    );
}

#[test]
fn neighbourhoods_share_anonymous_contextual_construction() {
    let fixture = Fixture::new(
        r#"xs := [1z 2z 3z 4z 5z]
total := &+/
prefix := &(@[ +/)
suffix := &(@] +/)
block := &(@][ 3n +/)
prefix_layout := & =>
    @[
        total
width := 3n
block_captured := &(@][ (@= width) (@= total))

!^ =>
    ! print (@ prefix xs, @ suffix xs, @ block xs)
    ! print (@ prefix_layout xs, @ block_captured xs)
"#,
    );
    accepts(
        &fixture,
        b"([1 3 6 10 15], [15 14 12 9 5], [6 9])\n([1 3 6 10 15], [6 9])\n",
    );
}

fn work(output: &Output) -> u64 {
    assert!(output.status.success(), "{output:?}");
    let profile = String::from_utf8_lossy(&output.stderr);
    profile
        .lines()
        .find_map(|line| line.strip_prefix("work_units\t"))
        .unwrap_or_else(|| panic!("no work counter in profile: {profile}"))
        .parse()
        .expect("numeric work counter")
}

#[test]
fn canonical_callback_values_have_no_implicit_unary_wrapper() {
    let fixture = Fixture::new("");
    let mut counts = Vec::new();
    for constructor in [
        "&(@: cb)",
        "&1:(@: cb)",
        "& =>\n    @: cb",
        "&1: =>\n    @: cb",
    ] {
        fixture.write(
            "main.flx",
            &format!(
                "cb := &(+ . 1z)\nmapped : [z] -> [z] := {constructor}\n!^ =>\n    ! print (@ mapped [1z 2z 3z 4z 5z])\n"
            ),
        );
        let result = run(&fixture, true, "profile", true);
        assert_eq!(result.stdout, b"[2 3 4 5 6]\n");
        counts.push((work(&result), work(&run(&fixture, false, "profile", true))));
    }
    let (modern, historical) = counts[0];
    assert_eq!(counts[2], (modern, historical));
    assert!(
        counts.iter().all(|&(value, _)| value == modern),
        "{counts:?}"
    );
    assert_eq!(counts[1], counts[3]);
    assert!(historical > counts[1].1, "{counts:?}");
}

#[test]
fn inferred_anonymous_callbacks_defer_enclosing_local_lookup() {
    for (constructor, deferred) in [
        ("&(@: cb)", true),
        ("& =>\n            @: cb", true),
        ("&1:(@: cb)", false),
        ("&1: =>\n            @: cb", false),
    ] {
        let fixture = Fixture::new(&format!(
            r#"cb := &(+ . 100z)
probe(u: ()): [z] :=
    xs : [z] := []
    before := later xs
    cb := &(+ . 1z)
    later(xs: [z]): [z] :=
        mapped := {constructor}
        @ mapped xs
    before

!^ =>
    ! print probe ()
"#,
        ));
        if deferred {
            accepts(&fixture, b"[]\n");
            let historical = run(&fixture, false, "run-hir", true);
            assert!(historical.status.success(), "{historical:?}");
            assert_eq!(historical.stdout, b"[]\n");
        } else {
            let output = run(&fixture, true, "check", true);
            assert!(!output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .contains("local `cb` is read before its initializer has finished"),
                "{output:?}"
            );
        }
    }
}

#[test]
fn capturing_width_and_callback_constructs_before_invocation_in_written_order() {
    let fixture = Fixture::new(
        r#"width := 2n
make_callback(n: z): [z] -> z := \xs -> + (+/ xs) n
rolling := &(@[] (@= width) (@= make_callback 10z))

!^ =>
    ! print (@ rolling [1z 2z 3z 4z], @ rolling [3z 5z 8z])
"#,
    );
    accepts(&fixture, b"([13 15 17], [18 23])\n");

    for (width, authored_line) in [("// 1n 0n", "main.flx:1:"), ("2n", "main.flx:3:")] {
        fixture.write(
            "main.flx",
            &format!(
                r#"width(x: ()): n := {width}
callback(x: ()): [z] -> z :=
    broken := // 1z 0z
    \xs -> + (+/ xs) broken

!^ =>
    ! print "before construction"
    held := &(@[] (@= width ()) (@= callback ()))
    ! print "after construction"
"#,
            ),
        );
        let check = run(&fixture, true, "check", false);
        assert!(check.status.success(), "{check:?}");
        let output = run(&fixture, true, "run-hir", false);
        assert_eq!(output.stdout, b"before construction\n");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains("division by zero"),
            "{error}"
        );
        assert!(error.contains(authored_line), "{error}");
    }
}

#[test]
fn capture_neither_reads_outer_holes_nor_implicitly_freezes_configuration() {
    for (source, expected) in [
        (
            "width := 2n\nrolling := &(@[] width +/)\n!^ =>\n    ! print (@ rolling [1z 2z 3z])\n",
            "cannot unify",
        ),
        (
            "rolling := &(@[] (@= # _) +/)\n",
            "a computed capture cannot access tacit arguments",
        ),
    ] {
        let fixture = Fixture::new(source);
        let output = run(&fixture, true, "check", false);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{output:?}"
        );
    }

    // A nested explicit abstraction inside a capture owns its own holes.
    let fixture = Fixture::new(
        r#"rolling := &(@[] (@= @@ &(+ _ _) (1n, 1n)) +/)

!^ =>
    ! print (@ rolling [1z 2z 3z])
"#,
    );
    accepts(&fixture, b"[3 5]\n");
}

#[test]
fn callback_reification_preserves_failure_origin_and_action_suspension() {
    let fixture = Fixture::new(
        r#"action_cb := &(print _)
handler : [z] -> [!(()^ioerr)] := &(@: action_cb)
actions := @ handler [1z 2z]
unsafe_cb := &(// 1z _)
maybe : ?z -> ?z := &(@: unsafe_cb)
absent : ?z := ?0

!^ =>
    ! print "cached"
    ! print (@ maybe absent)
    ! (?! .: 1n actions)
    ! (?! .: 2n actions)
"#,
    );
    accepts(&fixture, b"cached\n?0\n1\n2\n");

    let mut original = None;
    for constructor in ["&(@: cb)", "&1:(@: cb)", "& =>\n    @: cb"] {
        fixture.write(
            "main.flx",
            &format!(
                "cb := &(// 1z _)\nmapped := {constructor}\n\n!^ =>\n    ! print \"before\"\n    ! print (@ mapped [1z 0z])\n"
            ),
        );
        let output = run(&fixture, true, "run-hir", false);
        assert!(
            !output.status.success() && output.stdout == b"before\n",
            "{output:?}"
        );
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("main.flx:1:") && error.contains("division by zero"),
            "{error}"
        );
        if let Some(expected) = &original {
            assert_eq!(&output.stderr, expected);
        } else {
            original = Some(output.stderr);
        }
    }
}
