use flux_lang::{
    builtin_documentation,
    builtins::{self, SyntaxStatus},
    lexer::{lex, lex_canonical, Token},
};

#[test]
fn public_lexers_share_canonical_morphology() {
    let source = "@** @*: #.field #.1 #* */.1 */: */# @// @>. #. #*";
    let canonical = lex_canonical(source).unwrap();
    let public = lex(source).unwrap();
    assert_eq!(public, canonical);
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
