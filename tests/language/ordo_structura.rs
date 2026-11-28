use super::fixture::{rejects, Fixture};
use crate::support::script_output;

const NESTED: &str = r#"reading[~a] ::
    value : ~a
    unit  : s
station ::
    name    : s
    reading : reading[q]

samples := #[
    station => -- nominal table row
        name := "north"
        reading := reading =>
            value := 12.5q
            unit := "cm"
    station =>
        name := "south"
        reading := reading =>
            value := 18q
            unit := "m"
]

summarize(t:#station) :=
    rs := .reading t
    . =>
        names := .name t
        first := .value (?! (.: 1n rs))
        note := "literal => ; ,"

rows := #[
    . =>
        title := "one"
        payload := . =>
            x := 3z
    . =>
        title := "two"
        payload := . =>
            x := 4z
]

!^ =>
    report := summarize samples
    ! print (.names report, .first report, .note report, .title rows)
"#;

#[test]
fn offside_records_nest_in_implicit_and_explicit_scopes() {
    const EXPECTED: &str = "([north south], 25/2, literal => ; ,, [one two])\n";
    Fixture::new(NESTED).accepts("", EXPECTED);

    let source = NESTED
        .replace("note := ", "note:=   ")
        .replace('\n', "\r\n");
    let fixture = Fixture::new(&source);
    let path = fixture.path().join("main.flx");
    let out = script_output(fixture.path(), ["fmt"], &path);
    assert!(out.status.success(), "{:?}", out);
    let formatted = String::from_utf8(out.stdout).unwrap();
    assert!(formatted.contains("station => -- nominal table row"));
    assert!(formatted.contains("note := \"literal => ; ,\""));
    assert!(!formatted.contains('\r'));
    fixture.write("main.flx", &formatted);
    let again = script_output(fixture.path(), ["fmt"], &path);
    assert_eq!(again.stdout, formatted.as_bytes());
    fixture.accepts("", EXPECTED);
}

#[test]
fn qualified_nominals_and_lexical_scopes_keep_the_same_bindings() {
    let fixture = Fixture::new(
        r#"<< "./shapes.flx" : geometry
point :: { x:z, y:z }
square(x:z) :=
    squared := * x x
    point =>
        x := squared
        y := x
box(x:z) :=
    local :: { count:z, note:s }
    inner := local =>
        count := x
        note := "local"
    geometry.point =>
        x := .count inner
        y := * x 2z
!^ =>
    p := box 3z
    q := square 3z
    ! print (.x p, .y p, .x q, .y q)
"#,
    );
    fixture.write(
        "shapes.flx",
        r#"point :: { x:z, y:z }
>> (point)
"#,
    );
    fixture.accepts("", "(3, 6, 9, 3)\n");

    rejects(
        "notrow := 1z\nvalue := notrow =>\n    field := 2z\n",
        &["expected"],
    );
    rejects("row :: { a:z, a:z }\n", &["duplicate schema field", "a"]);
    rejects(
        "x := . =>\n    a := 1z\n    a := 2z\n",
        &["duplicate record field", "a"],
    );
}

#[test]
fn comma_data_separators_are_not_expression_or_shape_separators() {
    let explicit = r#"row :: { value:z, pair:.{a:s, b:z} }
make(xs: array[z; 2]):row :=
    row { value := +/ ,. xs, pair := .{ a := "a", b := 4z } }
names(x:.{key:s, count:n, | ~r}):s := .key x
pick(p:.{a:s, b:z}):z := ?= p =>
    .{a := _, b := x} : x
values := #{ "primary" : (make (form [2n] [2z 3z])), "backup" : (make (form [2n] [5z 6z])), }
!^ =>
    p := ?! (.: "primary" values)
    ! print (.value p, pick (.pair p), names (.{ key := "name", count := 1n, extra := 0b }))
"#;
    Fixture::new(explicit).accepts("", "(5, 4, name)\n");
    // Rewriting only these known fixture punctuation sites is equivalent
    // to the historical spelling, not a general migration.
    let historical = explicit
        .replace("value:z, pair:.{a:s, b:z}", "value:z; pair:.{a:s; b:z; };")
        .replace("+/ ,. xs, pair", "+/ ,. xs; pair")
        .replace("\"a\", b := 4z", "\"a\"; b := 4z")
        .replace("key:s, count:n, |", "key:s; count:n; |")
        .replace("a:s, b:z}", "a:s; b:z; }")
        .replace("a := _, b := x}", "a := _; b := x; }")
        .replace("[2z 3z])), \"backup\"", "[2z 3z])); \"backup\"")
        .replace("[5z 6z])), }", "[5z 6z])); }")
        .replace(
            "\"name\", count := 1n, extra",
            "\"name\"; count := 1n; extra",
        );
    Fixture::new(&historical).accepts("", "(5, 4, name)\n");

    rejects("x := .{ a := 1z b := 2z }", &["after a data member"]);
    rejects("x := .{ a := 1z,, b := 2z }", &["expected identifier"]);
}

#[test]
fn offside_fields_keep_effect_order_and_case_arrow_priority() {
    Fixture::new(
        r#"
constant(dummy:()) := ?= . =>
    _ : 3z
!^ =>
    row := . =>
        first := ^? ! print "first"
        next := ^? ! print "next"
    ! print (.first row, .next row, constant ())
"#,
    )
    .accepts("", "first\nnext\n((), (), 3)\n");
}
