use crate::support::{canonical_flux, configure_execution, script_output, TempDir};
use flux_lang::{
    hir::{self, CoreOp, ExprKind, Target},
    lexer::lex_canonical,
    migrate_path,
    parser::{parse_with_syntax, SyntaxPolicy},
    semantic::{self, Mode, Policy},
    MigrationTarget,
};
use std::{collections::BTreeMap, process::Output};

const SYMBOLS: [(&str, &str, CoreOp, usize); 5] = [
    ("#.", "arr.shape", CoreOp::ArrayShape, 1),
    ("#*", "form", CoreOp::ArrayForm, 2),
    ("*/.", "arr.dot", CoreOp::ArrayDot, 2),
    ("*/:", "arr.mul", CoreOp::ArrayMatMul, 2),
    ("*/#", "arr.contract", CoreOp::ArrayContract, 4),
];

const PROGRAM: &str = r#"shape : array[z] -> [n] => #. .
reshape/2 : [n] -> array[z] -> array[z] => #* $1 $2
dot/2 : array[z] -> array[z] -> z => */. $1 $2
matrix/2 : array[z | ~m ~k] -> array[z | ~k ~n] -> array[z | ~m ~n] =>
    */: $1 $2
contract/4 : [n] -> [n] -> array[z] -> array[z] -> array[z] => */# $1 $2 $3 $4

shape_ref : array[z] -> [n] := &#.
make_ref : [n] -> [z] -> array[z] := &#*
dot_ref : array[z] -> array[z] -> z := &*/.
matrix_ref : array[z] -> array[z] -> array[z] := &*/:
contract_ref : [n] -> [n] -> array[z] -> array[z] -> array[z] := &*/#

a := #* [2n 2n] [1z 2z 3z 4z]
v := #* [2n] [2z 3z]
v_ref := @@ make_ref ([2n], [2z 3z])
table : #.{ value:z } := #[]
m : array[z | 2 2] := matrix a (|: a)
zero : array[z |] := */# [1n] [1n] v v
outer : array[z | 2 2] := */# [] [] v v

!^ =>
    ! print (shape a, #. (reshape [4n] (|: a)), @ shape_ref zero)
    ! print (,. m, ,. (@@ matrix_ref (a, |: a)))
    ! print (dot v v, @@ dot_ref (v, v_ref), ,. zero, ,. outer)
    ! print (,. (contract [1n] [1n] v v), ,. (@@ contract_ref ([1n], [1n], v, v)))
"#;

fn qualified(source: &str) -> String {
    let mut qualified = "<< \"arr\"\n".to_owned();
    let mut copied = 0;
    for token in lex_canonical(source).unwrap() {
        if let Some((_, name, _, _)) = SYMBOLS
            .iter()
            .find(|(symbol, _, _, _)| *symbol == token.text)
        {
            qualified.push_str(&source[copied..token.start]);
            qualified.push_str(name);
            copied = token.end;
        }
    }
    qualified.push_str(&source[copied..]);
    qualified
}

fn run(directory: &TempDir, filename: &str, mode: &[&str], optimize: bool) -> Output {
    let mut command = canonical_flux();
    configure_execution(&mut command, !optimize, &[]);
    command.env("FLUX_OPTIMIZE", if optimize { "1" } else { "0" });
    command
        .current_dir(directory.path())
        .args(mode)
        .arg(filename)
        .output()
        .unwrap()
}

fn successful(output: Output) -> Vec<u8> {
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn symbolic_tensor_calls_references_and_tacit_heads_match_qualified_execution() {
    let directory = TempDir::with_script("flux-tensor-symbols", "modern.flx", PROGRAM);
    directory.write("qualified.flx", qualified(PROGRAM));
    assert!(successful(run(&directory, "modern.flx", &["check"], true)).is_empty());
    let formatted = successful(run(&directory, "modern.flx", &["fmt"], true));
    directory.write("formatted.flx", std::str::from_utf8(&formatted).unwrap());
    assert!(successful(run(&directory, "formatted.flx", &["fmt", "--check"], true)).is_empty());

    let expected = b"([2 2], [4], [])\n([5 11 11 25], [5 11 11 25])\n(13, 13, [13], [4 6 6 9])\n([13], [13])\n";
    for mode in [&[][..], &["run-hir"][..]] {
        for optimize in [false, true] {
            for file in ["modern.flx", "qualified.flx", "formatted.flx"] {
                assert_eq!(successful(run(&directory, file, mode, optimize)), expected);
            }
        }
    }
}

#[test]
fn checked_tensor_symbols_have_identical_targets_arities_and_types() {
    let summarize = |source| {
        let ast = parse_with_syntax(source, SyntaxPolicy::Canonical).unwrap();
        let checked = semantic::prepare(&ast, Mode::Script, Policy::TypedOnly).unwrap();
        let program = checked.hir().unwrap();
        hir::validate(program).unwrap();
        let mut counts = BTreeMap::new();
        let mut types = Vec::new();
        for node in &program.arena {
            let (op, arity) = match &node.kind {
                ExprKind::Call(Target::Builtin(op), args) => (*op, Some(args.len())),
                ExprKind::Reference(Target::Builtin(op)) => (*op, None),
                _ => continue,
            };
            if let Some((spelling, _, _, declared_arity)) =
                SYMBOLS.iter().find(|(_, _, symbol, _)| *symbol == op)
            {
                if let Some(arity) = arity {
                    assert_eq!(arity, *declared_arity, "{spelling}");
                }
                *counts.entry((*spelling, arity.is_some())).or_insert(0usize) += 1;
                types.push((op, arity, node.ty.clone()));
            }
        }
        for (spelling, _, _, _) in SYMBOLS {
            assert!(counts.contains_key(&(spelling, true)), "call {spelling}");
            assert!(
                counts.contains_key(&(spelling, false)),
                "reference {spelling}"
            );
        }
        types
    };
    let names = qualified(PROGRAM);
    assert_eq!(summarize(PROGRAM), summarize(&names));
}

#[test]
fn contractions_do_not_switch_meaning_by_rank_and_keep_shape_errors() {
    let directory = TempDir::new("flux-tensor-errors");
    for (expression, diagnostic) in [
        ("*/. (#* [1n 1n] [2z]) (#* [1n 1n] [3z])", "rank"),
        ("*/: (#* [1n] [2z]) (#* [1n] [3z])", "rank"),
        ("*/# [2n] [1n] (#* [1n] [2z]) (#* [1n] [3z])", "axis"),
        ("#* [3n] [2z]", "element"),
    ] {
        let source = format!("value := {expression}\n!^ =>\n    ! print value\n");
        directory.write("modern.flx", &source);
        directory.write("qualified.flx", qualified(&source));
        for mode in [&[][..], &["run-hir"][..]] {
            for file in ["modern.flx", "qualified.flx"] {
                let out = run(&directory, file, mode, false);
                let err = String::from_utf8_lossy(&out.stderr);
                assert!(
                    !out.status.success() && out.stdout.is_empty() && err.contains(diagnostic),
                    "expected {diagnostic:?}: {file}: {expression}: {err}"
                );
            }
        }
    }
}

#[test]
fn migration_separates_old_count_projection_and_reduction_without_rewriting_literals() {
    let old = r##"row := .{ values := [1z 2z 3z] };
len := #.values row;
count := #* [1z 2z] [3z 4z];
total := */.1 ([2z 3z], ());
!^ =>
    ! print (len, count, total, "#.values #* */.1")
"##;
    let directory = TempDir::with_script("flux-tensor-history", "old.flx", old);
    let ordo = migrate_path(directory.join("old.flx"), MigrationTarget::Ordo).unwrap();
    assert!(ordo.contains("#.values row"));
    let ordo_file = directory.write("ordo.flx", &ordo);
    let migrated = migrate_path(ordo_file, MigrationTarget::Signa).unwrap();
    for part in [
        "# .values row",
        "# * [1z 2z]",
        "*/ .1 (",
        r##""#.values #* */.1""##,
    ] {
        assert!(migrated.contains(part), "{part}: {migrated}");
    }
    directory.write("new.flx", &migrated);
    let historical = successful(script_output(directory.path(), ["run-hir"], "old.flx"));
    assert_eq!(historical, b"(3, 2, 6, #.values #* */.1)\n");
    assert_eq!(
        successful(run(&directory, "new.flx", &["run-hir"], true)),
        historical
    );
}
