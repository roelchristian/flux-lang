use super::fixture::{rejects, Fixture};
use crate::support::{flux, piped_output};
use flux_lang::{format_source, parser::needs_continuation};

#[test]
fn compact_and_layout_anonymous_functions_have_the_same_behavior() {
    for (square, affine, hold, nested) in [
        (
            "&(* . .)",
            "&2:(+ (* $1 $2) (@= + bias 1z))",
            "&(@= print \"deferred\")",
            "&(@: &(* . .))",
        ),
        (
            "& =>\n    * . .",
            "&2: =>\n    + (* $1 $2) (@= + bias 1z)",
            "& =>\n    @= print \"deferred\"",
            "& =>\n    @: &(* . .)",
        ),
    ] {
        Fixture::new(
            &r#"
bias := 7z
square: z -> z := SQUARE
affine/1: z -> z -> z := AFFINE
hold := HOLD
map_squares: [z] -> [z] := NESTED
!^ =>
    bias := 100z
    add_bias := affine 3z
    pending := @ hold ()
    ! print (@ square -3z, @ add_bias 4z, @ map_squares [1z 2z -3z], bias)
    ! pending
"#
            .replace("SQUARE", square)
            .replace("AFFINE", affine)
            .replace("HOLD", hold)
            .replace("NESTED", nested),
        )
        .accepts("", "(9, 20, [1 4 9], 100)\ndeferred\n");
    }
}

#[test]
fn compact_tacit_is_lexically_scoped_and_module_local() {
    let fixture = Fixture::new(
        r#"
<< "./geometry.flx" : geometry
step/1 => + . 10z
map_points/1 : [z] -> [z] => @: &(step .)
!^ =>
    ! print (geometry.square 5z, @ geometry.second 1z, map_points [1z 3z])
"#,
    );
    fixture.write(
        "geometry.flx",
        r#"
>> (square, second)
step/1 => + . 1z
square/1 : z -> z := &(* . .)
second : z -> z := @ &2:(step $2) 0z
"#,
    );
    fixture.accepts("", "(25, 2, [11 13])\n");
}

#[test]
fn compact_tacit_uses_normal_diagnostics_and_preserves_legacy_reference() {
    for (body, message) in [
        ("&()", "expected tacit operand"),
        ("&( + . )", "missing tacit operand"),
        ("&(* . . .)", "unexpected additional tacit operand"),
        ("&(* . .", "expected `)`"),
        ("&0:(.)", "tacit arity"),
        ("&65:($1)", "tacit arity"),
        ("&2z:($1)", "tacit arity"),
        ("&-2:($1)", "tacit arity"),
        ("&2:($3)", "outside arity"),
        ("&2:(.)", "bare `.` needs a unary"),
        ("&2:(@= $1)", "cannot access tacit arguments"),
        ("&2: ($1)", "not a referenceable callable"),
    ] {
        rejects(&format!("f := {body}"), &[message]);
    }
    Fixture::new(
        r#"
step/1 => + . 1z
left := &step
right := &(step)
identity := &.
valid64 := &64:($64)
!^ =>
    ! print (@ left 1z, @ right 2z, @ identity 4z)
"#,
    )
    .accepts("", "(2, 3, 4)\n");
}

#[test]
fn compact_tacit_keeps_eager_construction_and_delays_curried_bodies() {
    let source = r#"
fatal(x:z):z := // x 0z
choose : z -> z -> z := &2:(fatal $2)
!^ =>
    held := @ choose 2z
    ! print "partial"
    ! print (@ held 4z)
"#;
    let fixture = Fixture::new(source);
    for mode in ["", "run-hir"] {
        let run = fixture.cli(mode, "");
        assert!(!run.status.success(), "{run:?}");
        assert_eq!(run.stdout, b"partial\n");
        assert!(String::from_utf8_lossy(&run.stderr).contains("division by zero"));
    }

    let early = Fixture::new(
        r#"
f := &2:(? 1b $1 (@= // 1z 0z))
!^ =>
    ! print "not reached"
"#,
    );
    assert!(early.cli("check", "").status.success());
    for mode in ["", "run-hir"] {
        let run = early.cli(mode, "");
        assert!(!run.status.success() && run.stdout.is_empty(), "{run:?}");
        assert!(String::from_utf8_lossy(&run.stderr).contains("division by zero"));
    }
}

#[test]
fn compact_delimiters_keep_formatter_idempotence_and_repl_continuations() {
    let source = r#"
add : z -> z -> z := &2:(
+ $1
  -- Keep adjacency and this comment.
 $2)
sq : z -> z := &(* . .)
!^ =>
    ! print (@ (@ add 3z) (@ sq 4z))
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    assert!(formatted.contains("&2:(") && formatted.contains("&(* . .)"));
    assert!(formatted.contains("-- Keep adjacency and this comment."));
    Fixture::new(&formatted).accepts("", "19\n");

    assert!(needs_continuation("add := &2:(+ $1"));
    assert!(!needs_continuation("add := &2:(+ $1 $2)"));
    let repl = piped_output(
        &mut flux(),
        b"add : z -> z -> z := &2:(\n    + $1 $2\n)\n@ (@ add 3z) 5z\n:quit\n",
    );
    assert!(repl.status.success() && repl.stderr.is_empty(), "{repl:?}");
    assert_eq!(repl.stdout, b"8 : z\n");
}

#[test]
fn compact_prefix_is_an_explicit_tacit_scope_for_nested_layout() {
    let source = r#"
sum_pair : z -> z -> z := &2:(@ =>
    +
    $1
    $2
)
triple/1 : z -> z => + . &(* . 2z)
!^ =>
    ! print (@ (@ sum_pair 23z) 42z, triple 8z)
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    Fixture::new(&formatted).accepts("", "(65, 24)\n");
}

#[test]
fn compact_and_layout_lower_to_the_same_checked_operations() {
    use flux_lang::{parser, semantic};

    let checked = |unary: &str, binary: &str| {
        let source = format!(
            "sq: q -> q := {unary}\nf: q -> q -> q := {binary}\n!^ =>\n    ! print (@ (@ f 7q) 5q)\n"
        );
        let program = parser::parse(&source).unwrap();
        let prepared = semantic::prepare(
            &program,
            semantic::Mode::Script,
            semantic::Policy::TypedOnly,
        )
        .unwrap();
        prepared
            .hir()
            .unwrap()
            .arena
            .iter()
            .map(|node| {
                (
                    node.ty.clone(),
                    node.lift_mode,
                    format!("{:?}", node.kind),
                    format!("{:?}", node.evidence),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        checked("&(* . .)", "&2:(+ (@ sq $1) $2)"),
        checked("& =>\n    * . .", "&2: =>\n    + (@ sq $1) $2")
    );
}
