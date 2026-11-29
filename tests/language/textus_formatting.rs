use crate::fixture::{rejects_canonical as rejects, Fixture};

#[test]
fn format_literals_have_normal_curried_function_values() {
    Fixture::canonical(
        r#"
label := &"Hello, {:s}!"
contextual : z -> s := &"value {}"
tag/2 := &"{:s}: {:z}"
!^ =>
    ! print @ label "Ada"
    ! print @@ &"{:s}/{}" ("left", 9z)
    ! print @@ &"{2:s}, {1:s}; {1}" ("Ada", "Turing")
    ! print @ contextual 42z
    ! print tag "answer" 42z
    ! print @ ( @. &"Total: {:z}" &+/ ) [1z 2z 3z]
"#,
    )
    .accepts(
        "",
        "Hello, Ada!\nleft/9\nTuring, Ada; Ada\nvalue 42\nanswer: 42\nTotal: 6\n",
    );
}

#[test]
fn formatting_functions_work_as_ordinary_and_tacit_callbacks() {
    Fixture::canonical(
        r#"
greet => @: &"Hello, {:s}!"
!^ =>
    ! print @: &"number {:z}" [1z 2z]
    ! print greet ["Anna" "Marcus"]
    ! print $"nested {@ &"{:z}" 7z}"
"#,
    )
    .accepts(
        "",
        "[number 1 number 2]\n[Hello, Anna! Hello, Marcus!]\nnested 7\n",
    );
}

#[test]
fn formatting_rejects_invalid_numbering_and_unrenderable_annotations() {
    for (lit, message) in [
        ("\"text only\"", "requires a hole"),
        ("\"{} {1}\"", "cannot mix anonymous and indexed"),
        ("\"{0:s}\"", "format argument index"),
        ("\"{65:s}\"", "format argument index"),
        ("\"{2:s}\"", "missing argument 1"),
        ("\"{1:s} {1:z}\"", "conflicting types"),
        ("\"{:?z}\"", "must name a scalar type"),
        ("\"{oops}\"", "expected a decimal format index"),
        ("\"{} balanced {{}} \"", "no concrete scalar type"),
    ] {
        rejects(&format!("f := &{lit}\n"), &[message]);
    }
}

#[test]
fn bounded_format_options_support_type_context_and_unicode_scalar_width() {
    Fixture::canonical(
        r#"
!^ =>
    ! print @ &"|{:s:^6.2}|" "e\u{0301}é"
    ! print @ &"|{:r:>9.2}|" 1.125r
    ! print @ &"|{:<4}|" 'é'
    ! print @ &"{1:s:<4}/{1:>4}" "xy"
"#,
    )
    .accepts("", "|  é  |\n|     1.12|\n|é   |\nxy  /  xy\n");
}

#[test]
fn malformed_format_options_and_unsupported_precision_are_rejected() {
    for (hole, diagnostic) in [
        ("{:s:>4097}", "format width"),
        ("{:s:.1025}", "format precision"),
        ("{:s:>}", "requires a decimal width"),
        ("{:q:.2}", "precision expects s or r"),
    ] {
        rejects(&format!("f := &\"{hole}\"\n"), &[diagnostic]);
    }
}
