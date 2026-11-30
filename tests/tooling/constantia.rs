use crate::support::{canonical_flux, flux, TempDir};
use flux_lang::{
    builtin_documentation,
    builtins::{self, SyntaxStatus},
    lexer::{lex, lex_canonical, Token},
};
use std::{fs, path::Path, process::Output};

fn migrate(dir: &Path, file: &str) -> Output {
    canonical_flux()
        .current_dir(dir)
        .args(["migrate", "--to", "0.45", file])
        .output()
        .unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn constantia_preserves_resolution_operand_attachment_and_trivia() {
    let source = concat!(
        "<< \"arr\" : native\r\n",
        "<< \"./other.flx\" : other\r\n",
        "\r\n",
        "-- dim form native.dot @>~ #. */. @// ; all remain in this comment\r\n",
        "\r\n",
        "sample := form [2n] [2z 3z]\r\n",
        "shape := dim sample\r\n",
        "ns_shape := native.shape sample\r\n",
        "product := &native.dot\r\n",
        "mul/2 : array[z] -> array[z] -> array[z] => native.mul $1 $2\r\n",
        "contracted := native.contract [1n] [1n] sample sample\r\n",
        "f : z -> z => @** . .\r\n",
        "flip := @>~ &-\r\n",
        "r := .{ items := [2z 3z], dim := 19z }\r\n",
        "count := #.items r\r\n",
        "total := */.items r\r\n",
        "shadow(u: ()) :=\r\n",
        "    dim(x: z) := + x 10z\r\n",
        "    form(x: z) := + x 20z\r\n",
        "    + (dim 5z) (form 5z)\r\n",
        "note := \"dim form native.dot @>~ #. */. @// ;\"\r\n",
        "!^ =>\r\n",
        "    ! print (shape, ns_shape, @ (@ product sample) sample, ,. contracted)\r\n",
        "    ! print (f 3z, @@ flip (2z, 9z), count, total, shadow (), .dim r)\r\n",
        "    ! print (other.dot 9z, note)\r\n",
    );
    let dir = TempDir::with_script("constantia", "old.flx", source);
    let dependency = "dot(x: z): z := + x 1z\n>> (dot)\n";
    dir.write("other.flx", dependency);
    let candidate = success(migrate(dir.path(), "old.flx"));
    for syntax in [
        "sample := #* [2n]",
        "shape := #. sample",
        "ns_shape := #. sample",
        "product := &*/.",
        "=> */: $1 $2",
        "contracted := */# [1n]",
        "=> @* * . .",
        "flip := @~ &-",
        "count := # .items r",
        "total := */ .items r",
        "dim 5z",
        "form 5z",
        ".dim r",
        "other.dot 9z",
        "<< \"arr\" : native\r\n",
        "-- dim form native.dot @>~ #. */. @// ; all remain in this comment\r\n",
        "\"dim form native.dot @>~ #. */. @// ;\"\r\n",
    ] {
        assert!(
            candidate.contains(syntax),
            "missing {syntax:?} in {candidate}"
        );
    }
    assert_eq!(fs::read_to_string(dir.join("old.flx")).unwrap(), source);
    assert_eq!(
        fs::read_to_string(dir.join("other.flx")).unwrap(),
        dependency
    );
    dir.write("new.flx", candidate);
    for opt in ["0", "1"] {
        let original = success(
            flux()
                .current_dir(&dir)
                .args(["run-hir", "old.flx"])
                .env("FLUX_OPTIMIZE", opt)
                .output()
                .unwrap(),
        );
        let migrated = success(
            canonical_flux()
                .current_dir(&dir)
                .args(["run-hir", "new.flx"])
                .env("FLUX_OPTIMIZE", opt)
                .output()
                .unwrap(),
        );
        assert_eq!(original, migrated);
    }
}

#[test]
fn constantia_migrates_static_types_but_does_not_execute_a_script() {
    let source = "square : z -> z => * . .\nvalue : q := / 1q 0q\n!^ =>\n    ! print value\n";
    let dir = TempDir::with_script("constantia-static", "old.flx", source);
    assert_eq!(success(migrate(dir.path(), "old.flx")), source);
    dir.write("bad.flx", "value : z := \"wrong\"\n");
    let result = migrate(dir.path(), "bad.flx");
    assert!(!result.status.success() && result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("bad.flx:1"));
}

#[test]
fn canonical_morphology_and_historical_attachments_are_distinct() {
    let source = "@** @*: #.field #.1 #* */.1 */: */# @// @>. #. #*";
    let canonical = lex_canonical(source).unwrap();
    let historical = lex(source).unwrap();
    let spellings = |tokens: Vec<Token>| {
        tokens
            .into_iter()
            .map(|token| {
                assert_eq!(token.text, source[token.start..token.end]);
                token.text
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        spellings(canonical),
        [
            "@**", "@*:", "#.", "field", "#.", "1", "#*", "*/.", "1", "*/:", "*/#", "@//", "@>.",
            "#.", "#*"
        ]
    );
    assert_eq!(
        spellings(historical),
        [
            "@*", "*", "@", "*:", "#", ".field", "#", ".1", "#", "*", "*/", ".1", "*/", ":", "*/",
            "#", "@", "//", "@>", ".", "#", ".", "#", "*"
        ]
    );

    let attached = "&name &(* . .) &2:(- $1 $2) a/2 ~a -12z .field .1 mod.name";
    let left = lex(attached).unwrap();
    assert_eq!(left, lex_canonical(attached).unwrap());
    for text in [".field", ".1", "mod.name", "-12z"] {
        assert!(left.iter().any(|token| token.text == text));
    }
}

#[test]
fn new_operator_help_only_advertises_implemented_canonical_spellings() {
    for (symbol, arity) in [
        ("@~", 1),
        ("@**", 2),
        ("@#", 2),
        ("@*:", 1),
        ("#.", 1),
        ("#*", 2),
        ("*/.", 2),
        ("*/:", 2),
        ("*/#", 4),
        ("@>.", 2),
        ("@//", 1),
    ] {
        assert_eq!(
            builtins::syntax_status(symbol),
            Some(SyntaxStatus::Canonical),
            "{symbol}"
        );
        assert!(builtin_documentation(Some(symbol))
            .unwrap()
            .contains(&format!("Arity: {arity}\n")));
        let tokens = lex_canonical(symbol).unwrap();
        assert_eq!(tokens.len(), 1, "{symbol}");
        assert_eq!(tokens[0].text, symbol);
    }
    for (symbol, status) in [
        ("@>", SyntaxStatus::Retired),
        ("~:", SyntaxStatus::Retired),
        (";", SyntaxStatus::Canonical),
        ("~=", SyntaxStatus::Unimplemented),
        ("@?", SyntaxStatus::Historical { replacement: None }),
    ] {
        assert_eq!(builtins::syntax_status(symbol), Some(status));
    }
    let kleisli = builtin_documentation(Some("@>.")).unwrap();
    assert!(kleisli.contains("_M_"));

    for (symbol, meaning) in [
        ("=>", "body"),
        ("&", "Reify"),
        ("$", "pipeline"),
        (";", "stage"),
    ] {
        let help = builtin_documentation(Some(symbol)).unwrap();
        assert!(help.contains("structural syntax, not a callable operator"));
        assert!(help.contains(meaning) && !help.contains("Arity:"));
    }
    let old_action = builtin_documentation(Some("!^{")).unwrap();
    assert!(old_action.contains("historical syntax only"));
    assert!(old_action.contains("Canonical spelling: !^ =>"));
}

#[test]
fn active_symbolic_registry_spellings_have_stable_token_boundaries() {
    let operation_spellings = builtins::REGISTRY
        .iter()
        .flat_map(|op| std::iter::once(op.canonical).chain(op.aliases.iter().copied()));
    let function_spellings = builtins::FUNCTION_SYNTAX.iter().map(|form| form.spelling);
    for spelling in operation_spellings.chain(function_spellings).filter(|s| {
        !s.bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_alphabetic())
            && builtins::syntax_status(s) == Some(SyntaxStatus::Canonical)
    }) {
        let tokens = lex_canonical(spelling).unwrap();
        if spelling == "@=" {
            // Capture is a tacit grammar form recognized by attachment, not
            // a standalone callable token in ordinary prefix expressions.
            assert_eq!(
                tokens
                    .iter()
                    .map(|token| (token.text.as_str(), token.start, token.end))
                    .collect::<Vec<_>>(),
                [("@", 0, 1), ("=", 1, 2)]
            );
            continue;
        }
        assert_eq!(
            tokens,
            [Token {
                text: spelling.to_owned(),
                start: 0,
                end: spelling.len(),
            }],
            "{spelling}"
        );
    }
}
