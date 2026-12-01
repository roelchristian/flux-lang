use super::fixture::{rejects_canonical, Fixture};
use flux_lang::parser::{self, SyntaxPolicy};

#[test]
fn symbolic_callables_use_ordinary_lexical_scope_and_checked_references() {
    Fixture::canonical(
        r#"
%%/2 : z -> z -> z => +
via_tacit/2 => %% _ _
sum := &%%

local(value:z): z :=
    before := %% value 3z
    %%/2 : z -> z -> z => -
    before

!^ =>
    ! print (%% 4z 3z, @@ sum (2z, 5z), via_tacit 3z 4z, local 7z)
    ! print (% 7z 4z)
"#,
    )
    .accepts("", "(7, 7, 7, 4)\n3\n");
}

#[test]
fn linked_symbolic_callables_support_explicit_exports_and_derived_heads() {
    let fixture = Fixture::canonical(
        r#"
<< "./ops.flx" : op
<< "./ops.flx" : alias
direct := &alias.%%
folded := &op.%%/
scanned := &alias.%%\

!^ =>
    ! print (op.%% 10z 3z, @@ direct (10z, 3z))
    ! print (op.%%/ [10z 3z 2z], alias.%%\ [10z 3z 2z])
    ! print (@ folded [10z 3z 2z], @ scanned [10z 3z 2z])
"#,
    );
    let library = ">> %%\n%%/2 : z -> z -> z => -\n";
    let formatted = flux_lang::format_source(library).unwrap();
    assert!(formatted.contains("%%/2"), "{formatted}");
    fixture.write("ops.flx", &formatted);
    let caller = flux_lang::format_path(fixture.path().join("main.flx")).unwrap();
    assert!(
        caller.contains("op.%%/") && caller.contains(r"alias.%%\"),
        "{caller}"
    );
    fixture.write("main.flx", &caller);
    fixture.accepts("", "(7, 7)\n(?1 5, [10 7 5])\n(?1 5, [10 7 5])\n");
    let exported = &flux_lang::interface_path(fixture.path().join("ops.flx"))
        .unwrap()
        .exports[0];
    assert_eq!(exported.member.name, "%%");
    assert_eq!(exported.member.kind, parser::MemberKind::Callable(2));
}

#[test]
fn only_the_explicit_canonical_symbol_is_declarable() {
    for source in [
        "%/2 => +\n",
        "%%%%/2 => +\n",
        "%% => +\n",
        "%% := &+\n",
        "%%(left:z, right:z): z := + left right\n",
        "%%/2 => +\nx := 1z %% 2z\n",
        "%%/1 => .\nx := %%/ [2z 3z]\n",
    ] {
        rejects_canonical(source, &[]);
    }
    assert!(parser::parse_with_syntax("%%/2 => +\n", SyntaxPolicy::Historical).is_err());
}

#[test]
fn notatio_keeps_nonattached_primitive_and_historical_percent_tokens() {
    let words = |source: &str, syntax: SyntaxPolicy| {
        syntax
            .lex(source)
            .unwrap()
            .into_iter()
            .map(|token| token.text)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        words("%% % % %%%", SyntaxPolicy::Canonical),
        ["%%", "%", "%", "%", "%", "%"],
    );
    assert_eq!(
        words("%% % % %%%", SyntaxPolicy::Historical),
        ["%", "%", "%", "%", "%", "%", "%"],
    );
    Fixture::canonical("!^ =>\n    ! print (% % 17z 5z 3z)\n").accepts("", "2\n");
    Fixture::new("!^{ ! print (%% 17z 5z 3z); };").accepts("", "2\n");
}

#[test]
fn symbolic_elevatio_uses_the_same_checked_lifting_in_all_lexical_forms() {
    let fixture = Fixture::canonical(
        r#"
<< "./ops.flx" : op
%%/2 : z -> z -> z => -
ref : ?z -> ?z -> ?z := &op.%%@
via/2 : ?z -> ?z -> ?z => %%@
!^ =>
    ! print (%%@ (?1 8z) (?1 3z), op.%%@ (?1 8z) (?1 3z))
    ! print (@@ ref ((?1 2z), (?1 3z)), via (?1 4z) (?1 3z))
"#,
    );
    fixture.write("ops.flx", ">> %%\n%%/2 : z -> z -> z => +\n");
    let formatted = flux_lang::format_path(fixture.path().join("main.flx")).unwrap();
    assert!(
        formatted.contains("%%@") && formatted.contains("op.%%@"),
        "{formatted}"
    );
    fixture.write("main.flx", &formatted);
    fixture.accepts("", "(?1 5, ?1 11)\n(?1 5, ?1 1)\n");
}
