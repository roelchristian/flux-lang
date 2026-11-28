//! Saturated nominal record applications retain their declaration identity and
//! checked field types independently of the physical row representation.
use super::{hir_validation::checked, run_script, script};
use crate::support::flux;
use flux_lang::{
    hir::{self, ExprKind, TableSchema},
    types::{Prim, Type},
};
use std::{fs, rc::Rc};

const GENERIC: &str = r#"
box[~a] ::
    item : ~a
pair[~a,~b] ::
    left : box[~a]
    right : box[~b]
unwrap(x:box[~a]):~a := .item x
make(x:~a):box[~a] := box { item := x }
"#;

#[test]
fn constructors_fields_and_empty_rows_instantiate_independently() {
    let program = format!(
        "{GENERIC}\n{}",
        r#"
empty(x:~a):#box[~a] := #[]
p := pair { right := make "text"; left := make 7z }
xs := #[make 1.20d make 2.00d]
!^ =>
    ! print (unwrap (.left p), unwrap (.right p), .item xs, # empty "s", # empty 5z)
"#
    );
    let f = script("nominal-records", &program);
    for mode in ["0", "1"] {
        for args in [&[][..], &["run-hir"][..], &["check"][..]] {
            let out = flux()
                .current_dir(f.path())
                .env("FLUX_OPTIMIZE", mode)
                .args(args)
                .arg("test.flx")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                if args == ["check"] {
                    ""
                } else {
                    "(7, text, [1.20 2.00], 0, 0)\n"
                }
            );
        }
    }

    let p = checked(&format!(
        "{GENERIC}\nzrows:#box[z] := #[]\nsrows:#box[s] := #[]\n"
    ));
    for (index, primitive) in [Prim::Z, Prim::S].into_iter().enumerate() {
        let layouts: Vec<_> = p
            .arena
            .iter()
            .filter(|n| matches!(n.ty, Type::Table(_)))
            .collect();
        assert_eq!(
            *layouts[index].table_schema.clone().unwrap(),
            TableSchema::Named(vec![("item".into(), Type::Prim(primitive))])
        );
    }
}

#[test]
fn nominal_recursive_forward_and_phantom_types_need_no_runtime_sample() {
    let f = script(
        "recursive-records",
        r#"
leftbox[~a] ::
    next : ?rightbox[~a]
rightbox[~a] ::
    parent : ?leftbox[~a]
    item : ~a
tag[~a] ::
    label : s
leaf:rightbox[z] := rightbox { item := 9z, parent := ?0 }
root:leftbox[z] := leftbox { next := ?1 leaf }
token(x:~a):tag[~a] := tag { label := "checked" }
!^ =>
    ! print (.item (?! (.next root)), .label (token 3n))
"#,
    );
    let out = run_script(&f, &["run-hir"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "(9, checked)\n");
}

#[test]
fn malformed_record_templates_and_instances_are_rejected() {
    for (decl, detail) in [
        ("a:box := make 1z", "expects 1 type argument"),
        ("a:box[z,s] := make 1z", "expects 1 type argument"),
        ("a:box[s] := make 1z", "cannot unify"),
        ("a:box[z] := .{ item := 1z }", "cannot unify"),
        ("a:=box { extra := 1z }", "field"),
        ("bad[~a] :: { field:~b; };", "declared type parameters"),
        ("bad[~a] :: { field:_; };", "declared type parameters"),
        (
            "bad[~a] :: { field:.{ | ~r }; };",
            "declared type parameters",
        ),
        (
            "bad[~a] :: { field:z; }; x := bad { field := 1z; };",
            "phantom",
        ),
    ] {
        let f = script("bad-record", &format!("{GENERIC}\n{decl}\n"));
        let out = run_script(&f, &["check"]);
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(detail),
            "{decl}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn checked_nominal_fields_and_table_layouts_reject_forged_substitutions() {
    let p = checked(&format!("{GENERIC}\na := make 7z\nzrows:#box[z] := #[]\n"));
    let mut wrong_field = p.clone();
    let node = wrong_field
        .arena
        .iter_mut()
        .find(|n| matches!(n.kind, ExprKind::Record(_)))
        .unwrap();
    let Type::Applied(_, args) = &mut node.ty else {
        panic!("expected applied generic schema")
    };
    args[0] = Type::Prim(Prim::S);
    assert!(hir::validate(&wrong_field)
        .unwrap_err()
        .message
        .contains("nominal schema"));
    let mut wrong_table = p;
    let node = wrong_table
        .arena
        .iter_mut()
        .find(|n| matches!(n.ty, Type::Table(_)))
        .unwrap();
    node.table_schema = Some(Rc::new(TableSchema::Named(vec![(
        "item".into(),
        Type::Prim(Prim::S),
    )])));
    assert!(hir::validate(&wrong_table)
        .unwrap_err()
        .message
        .contains("table layout"));
}

#[test]
fn generic_module_schemas_keep_linked_identity() {
    let f = script(
        "generic-module",
        r#"
<< "models.flx" : m
box[~a] :: { item: ~a; }
x:m.box[z] := m.make 3z
local:box[s] := box { item := "local" }
!^ =>
    ! print (.item x, .item local)
"#,
    );
    fs::write(
        f.join("models.flx"),
        ">> (box,make)\nbox[~a] ::\n    item : ~a\nmake(x:~a):box[~a] := box { item := x }\n",
    )
    .unwrap();
    let out = run_script(&f, &["run-hir"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "(3, local)\n");
    fs::write(
        f.join("test.flx"),
        "<< \"models.flx\" : m\nbox[~a] :: { item:~a; };\nx:box[z] := m.make 3z\n",
    )
    .unwrap();
    let out = run_script(&f, &["check"]);
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("unify"));
}

#[test]
fn interface_lists_all_record_parameters_in_declaration_order() {
    let f = script(
        "generic-interface",
        r#"
>> (entry, token, plain, nested)
entry[~phantom,~value,~tag] ::
    tag : ~tag
    value : ~value
token[~unused] ::
    label : s
plain ::
    label : s
nested[~a] ::
    record : entry[~a,s,z]
"#,
    );
    let out = run_script(&f, &["interface"]);
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(!stdout.contains('\0'), "{stdout}");
    let lines: Vec<_> = stdout.lines().skip(1).collect();
    assert_eq!(lines.len(), 4, "{stdout}");
    let generic = |line: usize, name: &str| {
        let (params, row) = lines[line]
            .strip_prefix(&format!("  record {name}["))
            .and_then(|rest| rest.split_once("]: "))
            .unwrap_or_else(|| panic!("missing generic record header: {stdout}"));
        let parameters: Vec<_> = params.split(',').collect();
        assert!(parameters.iter().all(|param| param.starts_with('~')));
        (parameters, row)
    };
    let (params, row) = generic(0, "entry");
    assert_eq!(params.len(), 3);
    assert_eq!(row, format!(".{{tag:{}; value:{};}}", params[2], params[1]));
    let (params, row) = generic(1, "token");
    assert_eq!(params.len(), 1);
    assert_eq!(row, ".{label:s;}");
    assert_eq!(lines[2], "  record plain: .{label:s;}");
    let (params, row) = generic(3, "nested");
    assert_eq!(params.len(), 1);
    assert_eq!(row, format!(".{{record:entry[{},s,z];}}", params[0]));
}

#[test]
fn a_private_nominal_argument_cannot_escape_in_an_exported_field() {
    let f = script("private-template", "<< \"models.flx\" : m\n");
    fs::write(f.join("models.flx"),
        ">> (public, box)\nsecret :: { id:z; };\nbox[~a] :: { item:~a; };\npublic[~a] :: { outer:~a; inner:box[secret]; };\n").unwrap();
    let out = run_script(&f, &["check"]);
    assert!(
        !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("private nominal type")
            && String::from_utf8_lossy(&out.stderr).contains("secret"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn typed_empty_row_schema_round_trips_in_binary_codecs_without_sampling() {
    for module in ["arrow", "parquet"] {
        let source = format!(
            r#"
<< "{module}" : wire
box[~a] ::
    item : ~a
empty:#box[z] := #[]
out := wire.write "table.bin" empty
input:!(#box[z]^dataerr) := wire.read "table.bin"
!^ =>
    ! print (! out)
    ! print (^{{ rows := ^? ! input; # rows }})
"#
        );
        for mode in ["0", "1"] {
            let f = script("empty-schema-codec", &source);
            let checked = run_script(&f, &["check"]);
            assert!(
                checked.status.success(),
                "{}",
                String::from_utf8_lossy(&checked.stderr)
            );
            assert!(!f.join("table.bin").exists());
            let out = flux()
                .current_dir(f.path())
                .env("FLUX_OPTIMIZE", mode)
                .args(["run-hir", "test.flx"])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{module}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&out.stdout), "ok ()\nok 0\n");
        }
    }
}

#[test]
fn generic_codec_schema_uses_checked_element_not_first_row() {
    let f = script(
        "generic-codecs",
        r#"
<< "json"
<< "csv"
box[~a] ::
    item : ~a
decoded:box[box[z]]^jsonerr := json.decode "{\"item\":{\"item\":12}}"
nested := ^= decoded =>
    _ : box { item := box { item := 0z } }
!^ =>
    rows:#box[d] := ^= ! csv.read "samples.csv" =>
        _ : #[]
    ! print (.item (.item nested), .item rows)
"#,
    );
    fs::write(f.join("samples.csv"), "item\n1.20\n2.00\n").unwrap();
    let out = run_script(&f, &["run-hir"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "(12, [1.20 2.00])\n");
}

#[test]
fn structural_literal_fields_agree_with_the_checked_row() {
    let mut program = checked("value := .{ count := 7z; label := \"ready\" }\n");
    let literal = program
        .arena
        .iter_mut()
        .find(|node| matches!(node.kind, ExprKind::Record(_)))
        .unwrap();
    let Type::Record(row) = &mut literal.ty else {
        panic!("expected a checked structural row");
    };
    row.fields[0].1 = Type::Prim(Prim::B);
    let rejected = hir::validate(&program).unwrap_err();
    assert!(
        rejected.message.contains("checked structural row"),
        "{rejected}"
    );
}
