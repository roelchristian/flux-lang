use super::fixture::{rejects_canonical, Fixture};

#[test]
fn projection_bundles_evaluate_root_once_and_reuse_checked_paths() {
    Fixture::canonical(r#"
project => .[.outer.a .b]
named := &.[other := .b, item := .outer.a]
rows := [(.{a := 1z}, 3z) (.{a := 2z}, 4z)]
values := .[.1.a .2] rows
mapped := @: .[.1.a .2] rows
make := ! =>
    printed := ! print "once"
    .{outer := .{a := 12z}, b := 14z}
!^ =>
    record := ! make
    ! print (.[.outer.a .b] record, project record)
    ! print (.[item := .outer.a, other := .b] (! make), @ named record)
    ! print (values, mapped)
"#)
    .accepts("", "once\n((12, 14), (12, 14))\nonce\n({item := 12; other := 14}, {other := 14; item := 12})\n(([1 2], [3 4]), [(1, 3) (2, 4)])\n");
}

#[test]
fn mixed_edits_preserve_legacy_transform_and_use_root_once() {
    Fixture::canonical(r#"
twice(x:z):z := * 2z x
edit => .={a := 7z, b => twice}
root := .{a := 2z, b := 3z, c := 4z}
make := ! =>
    printed := ! print "once"
    root
!^ =>
    ! print .={a := 7z, b => twice} (! make)
    ! print (edit root, .@{b := twice} root, root)
"#)
    .accepts("", "once\n{a := 7; b := 6; c := 4}\n({a := 7; b := 6; c := 4}, {a := 2; b := 6; c := 4}, {a := 2; b := 3; c := 4})\n");
}

#[test]
fn structural_expansion_preserves_field_and_evaluation_order() {
    Fixture::canonical(
        r#"
first := ! =>
    printed := ! print "a"
    .{a := 1z}
middle := ! =>
    printed := ! print "b"
    2z
last := ! =>
    printed := ! print "c"
    .{c := 3z}
!^ =>
    ! print .{ .. (! first), b := ! middle, .. (! last) }
"#,
    )
    .accepts("", "a\nb\nc\n{a := 1; b := 2; c := 3}\n");
}

#[test]
fn incompatible_shapes_fail_independently_of_lowering() {
    rejects_canonical(
        "x := .[a := .a, a := .b] .{a := 1z, b := 2z}\n",
        &["duplicate projection bundle label"],
    );
    rejects_canonical(
        "x := .={a := 1z, a.b => +} .{a := .{b := 2z}}\n",
        &["overlapping paths"],
    );
    rejects_canonical("x := .{ .. .{a := 1z}, a := 2z }\n", &["duplicate"]);
    rejects_canonical("x := .{ .. 1z }\n", &["record"]);
}

#[test]
fn formatter_preserves_projection_attachment_and_edit_roles() {
    let f = Fixture::canonical(
        "twice(x:z):z := * 2z x\nr := .{a := 1z, b := 2z}\na := .[.a .b] r\nb := .={a := 3z, b => twice} r\nc := .{ .. r, d := 4z }\n!^ =>\n    ! print a\n",
    );
    let out = f.cli("fmt", "");
    assert!(out.status.success(), "{out:?}");
    let formatted = String::from_utf8(out.stdout).unwrap();
    assert!(
        formatted.contains(".[.a .b]") && formatted.contains("b => twice"),
        "{formatted}"
    );
    let f = Fixture::canonical(&formatted);
    let second = f.cli("fmt", "");
    assert!(second.status.success(), "{second:?}");
    assert_eq!(String::from_utf8(second.stdout).unwrap(), formatted);
    f.accepts("", "(1, 2)\n");
}

#[test]
fn mixed_edit_callback_fails_only_after_replacement_and_root_effects() {
    let f = Fixture::canonical(
        r#"
mark(label:s, value:~a): !~a := ! =>
    printed := ! print label
    value
boom(x:z): z := // x 0z
!^ =>
    ! print .={b => boom, a := ! (mark "replacement" 7z)} (! (mark "root" .{a := 2z, b := 3z}))
"#,
    );
    for mode in ["", "run-hir"] {
        let out = f.cli(mode, "");
        assert!(!out.status.success(), "{mode}: {out:?}");
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            "replacement\nroot\n"
        );
        assert!(String::from_utf8(out.stderr)
            .unwrap()
            .contains("division by zero"));
    }
}

#[test]
fn selector_only_attachment_does_not_steal_ordinary_adjacent_sequence_operands() {
    Fixture::canonical(
        r#"
consume(f:z -> z, xs:[z]): ([z], z) := (xs, @ f 4z)
result := consume .[.a .{a := 1z}]
!^ =>
    ! print result
"#,
    )
    .accepts("", "([1], 4)\n");
}
