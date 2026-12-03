//! Exercise the public surface in the default and generic typed evaluators.
use super::script::{rejects, Script};

fn program(source: &str) -> Script {
    Script::new(
        "flux-record-optics",
        "main.flx",
        &format!("<< \"rec\"\n{source}\n"),
    )
}

#[test]
fn composition_preserves_nominal_identity_order_and_unchanged_siblings() {
    let fixture = program(
        r#"
point[~a] ::
    val : ~a
    code : s
sample ::
    inner : point[z]
source := sample { inner := point { val := 4z, code := "kept" } }
p:lens[sample,z] := rec.then (rec.path &.inner) (rec.path &.val)
read := @ &rec.get p
b:sample := rec.set p 9z source
inc/1:z->z => + . 1z
c := rec.over p &inc b
tag(x) := rec.merge .{ label := "first" } x
strip(x) := rec.drop &.rm x
!^ =>
    ! print (@ read source, @ read b, @ read c, .code (.inner c))
    ! print strip (tag .{ start := 1, rm := 2, other := 3 })
    ! print rec.merge .{ a := 4 } .{ b := 5, c := 6 }
"#,
    );
    let expected =
        "(4, 9, 10, kept)\n{label := first; start := 1; other := 3}\n{a := 4; b := 5; c := 6}\n";
    fixture.accepts(expected);
    let generic = fixture
        .command(Some("run-hir"))
        .env("FLUX_OPTIMIZE", "0")
        .output()
        .unwrap();
    assert!(
        generic.status.success(),
        "{}",
        String::from_utf8_lossy(&generic.stderr)
    );
    assert_eq!(generic.stdout, expected.as_bytes());
}

#[test]
fn absence_skips_callback_and_typed_empty_nominal_table_keeps_layout() {
    program(
        r#"
<< "df"
box[~a] ::
    value : ~a
p:lens[box[q],q] := rec.path &.value
bad(x:q):q := / x 0q
unchanged(row:box[q]):box[q] := rec.set p 9q row
rows:#box[q] := #[]
note(x:q):!q := (! =>
    x
)
task:box[!q] := box { value := note 3q }
copy(a:!q):!q := a
preserved := rec.over (rec.path &.value) &copy task
!^ =>
    ! print (rec.over_some p &bad ?0, rec.preview p ?0, rec.preview p (?1 box { value := 7q }))
    ! print (.value df.select &unchanged rows, ! (.value preserved))
"#,
    )
    .accepts("(?0, ?0, ?1 7)\n([], 3)\n");
}

#[test]
fn dynamic_labels_different_focus_types_nominal_loss_and_collisions_are_static_errors() {
    for (source, expected) in [
        ("v := rec.path (\\x -> x)", "authored named field selector"),
        ("v := rec.drop &.z .{ x := 1 }", "no field"),
        ("v := rec.set (rec.path &.x) \"no\" .{ x := 1z }", "unify"),
        (
            "v := rec.merge .{ x := 1 } .{ x := 2 }",
            "duplicate row field",
        ),
        (
            "tag(x) := rec.merge .{ k := 1z } x\nv := tag .{ k := 2z }",
            "duplicate row field",
        ),
        ("tag(x) := rec.merge x .{ k := 1z }", "open left row tail"),
        ("tag(x,y) := rec.merge x y", "two open row tails"),
        (
            "v:lens[[.{ x:z }],[z]] := rec.path &.x",
            "expected a record",
        ),
        (
            "point :: { x:z }\nv := rec.drop &.x point { x := 1z }",
            "structural record",
        ),
        (
            "point :: { x:z }\nv := rec.merge .{ y := 2 } point { x := 1z }",
            "structural record",
        ),
        ("v := &rec.path", "not a function reference"),
        ("v := &rec.drop", "not a function reference"),
        ("v := rec.path &.1", "named field selector"),
    ] {
        rejects(&program(source), source, &[expected]);
    }
}

#[test]
fn path_composition_is_admitted_before_allocation() {
    let fixture = program(
        r#"
box :: { x:z }
nested :: { b:box }
p:lens[nested,z] := rec.then (rec.path &.b) (rec.path &.x)
!^ =>
    ! print rec.get p nested { b := box {x:=4z} }
"#,
    );
    for optimize in ["0", "1"] {
        let out = fixture
            .command(Some("run-hir"))
            .env("FLUX_OPTIMIZE", optimize)
            .env("FLUX_MAX_ELEMENTS", "1")
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("element limit"),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn merged_rows_and_checked_table_layout_agree_even_without_rows() {
    program(
        r#"
<< "df"
prefix(row) := rec.merge .{ label := "site" } row
unchanged(row) := rec.merge row .{}
item := .{ a := 1, b := 2 }
empty:#.{a:z,b:z} := #[]
!^ =>
    ! print unchanged item
    ! print #[prefix item]
    ! print df.schema (df.select &prefix empty)
"#,
    )
    .accepts("{a := 1; b := 2}\n#[{label := site; a := 1; b := 2}]\n[(label, s) (a, z) (b, z)]\n");
}

#[test]
fn closed_and_open_projections_preserve_reordered_records() {
    program(
        r#"
closed(row:.{first:z, second:z}):z := .first row
selector:.{first:z,second:z} -> z := &.second
open(row) := .first row
normal := .{ first := 1z, second := 2z }
reversed := .{ second := 4z, first := 3z }
!^ =>
    ! print (closed normal, closed reversed, @ selector normal, @ selector reversed)
    ! print (open reversed, reversed)
    ! print (== normal .{ second := 2z, first := 1z })
    ! print (rec.merge .{ prefix := 7z } reversed)
"#,
    )
    .accepts("(1, 3, 2, 4)\n(3, {second := 4; first := 3})\n1b\n{prefix := 7; second := 4; first := 3}\n");
}
