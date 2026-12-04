//! Projection semantics retain multiplicity, stable ties and empty schemas.
use flux_lang::{
    hir, parser,
    semantic::{self, Mode, Prepared},
    FsInput, RuntimeOptions,
};

fn options(optimize: bool) -> RuntimeOptions {
    RuntimeOptions {
        optimize,
        ..RuntimeOptions::default()
    }
}

fn prepare(source: &parser::Program) -> Prepared<'_> {
    semantic::prepare(source, Mode::Script).unwrap()
}

const FORMS: &[(&str, &str)] = &[
    (
        "Three maps",
        r#"joined := *=[.id] ledger accounts
ordered := >:[.1.due] joined
names := @: .2.name ordered
due := @: .1.due ordered
paid := @: .1.paid ordered
"#,
    ),
    (
        "Direct paths",
        r#"joined := *=[.id] ledger accounts
ordered := >:[.1.due] joined
names := .2.name ordered
due := .1.due ordered
paid := .1.paid ordered
"#,
    ),
    (
        "Table bundle",
        r#"joined := *=[.id] ledger accounts
ordered := >:[.1.due] joined
projected := #[.{.2.name, .1.due, .1.paid} ; ordered]
names := .name projected
due := .due projected
paid := .paid projected
"#,
    ),
];
use flux_lang::types::{Prim, Type};

fn verify(ledger: &str, accounts: &str, expected: &str) {
    for &(form, fixture) in FORMS {
        // Exercise the authored bridge rather than a copied implementation.
        // Annotations also check closed column types for empty outputs.
        let projection = fixture
            .replace("names :=", "names : [s] :=")
            .replace("due :=", "due : [z] :=")
            .replace("paid :=", "paid : [z] :=");
        let source = format!(
            r#"ledger : #.{{id:z, due:z, paid:z}} := {ledger}
accounts : #.{{id:z, name:s}} := {accounts}
{projection}
!^ =>
    ! print (names, due, paid)
    ! print (# ledger, # accounts, # joined, # ordered, # names, # due, # paid)
"#
        );
        let parsed = parser::parse(&source).unwrap_or_else(|error| panic!("{form}: {error}"));
        let prepared = prepare(&parsed);
        let program = prepared.hir();
        hir::validate(program).unwrap();
        if form == "Table bundle" {
            // Empty outputs must carry the same closed heterogeneous schema;
            // inspecting values alone would miss a lost empty-table layout.
            let definition = program
                .groups
                .iter()
                .flatten()
                .find(|definition| source[definition.span.start..].starts_with("projected :="))
                .expect("checked projected declaration");
            assert_eq!(
                program.arena[definition.body.0].table_schema.as_deref(),
                Some(&hir::TableSchema::Named(vec![
                    ("name".into(), Type::Prim(Prim::S)),
                    ("due".into(), Type::Prim(Prim::Z)),
                    ("paid".into(), Type::Prim(Prim::Z)),
                ])),
                "{form}: projection schema"
            );
        }
        for optimize in [false, true] {
            let mut sink = Vec::new();
            let (outcome, _) = prepared
                .run_with_host_resource_metrics(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut sink,
                    options(optimize),
                )
                .unwrap_or_else(|error| panic!("{form}/{optimize}: {error}\n{source}"));
            assert_eq!(outcome.status, 0, "{form}/{optimize}");
            assert_eq!(sink, expected.as_bytes(), "{form}/{optimize}");
        }
    }
}

#[test]
fn projection_forms_preserve_join_multiplicity_stable_ties_and_column_types() {
    verify(
        "#[.{id := 1z, due := 20z, paid := 18z}\n\
            .{id := 2z, due := 10z, paid := 9z}\n\
            .{id := 1z, due := 10z, paid := 7z}\n\
            .{id := 3z, due := 0z, paid := 0z}\n\
            .{id := 1z, due := 10z, paid := 10z}]",
        "#[.{id := 1z, name := \"gold\"}\n\
            .{id := 2z, name := \"silver\"}\n\
            .{id := 1z, name := \"bronze\"}]",
        concat!(
            "([silver gold bronze gold bronze gold bronze], ",
            "[10 10 10 10 10 20 20], [9 7 7 10 10 18 18])\n",
            "(5, 3, 7, 7, 7, 7, 7)\n"
        ),
    );
}

#[test]
fn projection_forms_preserve_empty_join_columns_and_checked_schema() {
    let ledger = "#[.{id := 1z, due := 20z, paid := 18z}]";
    let accounts = "#[.{id := 2z, name := \"unmatched\"}]";
    for (left, right, counts) in [
        (ledger, accounts, "(1, 1, 0, 0, 0, 0, 0)\n"),
        ("#[]", accounts, "(0, 1, 0, 0, 0, 0, 0)\n"),
        (ledger, "#[]", "(1, 0, 0, 0, 0, 0, 0)\n"),
        ("#[]", "#[]", "(0, 0, 0, 0, 0, 0, 0)\n"),
    ] {
        verify(left, right, &format!("([], [], [])\n{counts}"));
    }
}
