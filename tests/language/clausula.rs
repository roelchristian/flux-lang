use super::fixture::{rejects_canonical, Fixture};

#[test]
fn recursive_clauses_lower_to_one_exhaustive_lexical_callable() {
    let fixture = Fixture::canonical(
        r#"
tree ::
    | leaf z
    | node tree tree

size =>
    (leaf _) : 1n
    (node left right) : + (size left) (size right)

!^ =>
    ! print (size (node (leaf 1z) (node (leaf 2z) (leaf 3z))))
"#,
    );
    fixture.accepts("", "3\n");
}

#[test]
fn typed_multi_argument_clauses_use_exact_arity_and_branch_local_blocks() {
    Fixture::canonical(
        r#"
pick/2 : ?z -> z -> z =>
    ?1 item _ : item
    ?0 seed :
        next := + seed 1z
        next

swap/1 : (z,b) -> (b,z) =>
    (item, flag) : (flag, item)

!^ =>
    ! print (pick (?1 7z) 1z, pick ?0 3z, swap (2z, 1b))
"#,
    )
    .accepts("", "(7, 4, (1b, 2))\n");
}

#[test]
fn clausal_callables_keep_ordered_match_admission_and_arity_errors() {
    for (source, diagnostic) in [
        ("bad =>\n    ?1 x : x\n", "nonexhaustive match"),
        (
            "bad =>\n    _ : 1z\n    ?0 : 2z\n",
            "unreachable match pattern",
        ),
        ("bad/2 =>\n    x x : x\n", "duplicate match binder"),
        (
            "bad/2 =>\n    ?1 x y : x\n    ?0 : 2z\n",
            "exactly 2 patterns",
        ),
        ("bad =>\n    _ _ : 1z\n", "write an explicit /N"),
        ("bad =>\n    _ :\n", "expected an indented clause body"),
    ] {
        rejects_canonical(source, &[diagnostic]);
    }
}

#[test]
fn ordinary_offside_tacit_bodies_are_not_treated_as_clauses() {
    Fixture::canonical(
        r#"
magnitude =>
    | .
plus/2 =>
    +
!^ =>
    ! print (magnitude (-: 7z), plus 2z 3z)
"#,
    )
    .accepts("", "(7, 5)\n");
}

#[test]
fn formatted_linked_clauses_keep_their_exported_lexical_arity() {
    let fixture = Fixture::canonical(
        r#"
<< "./choices.flx" : c
!^ =>
    ! print (c.measure ?0, c.measure (?1 9z))
"#,
    );
    let lib = r#"
>> measure
measure : ?z -> z =>
    ?0 : 0z
    (?1 item) : item
"#;
    let formatted = flux_lang::format_source(lib).unwrap();
    fixture.write("choices.flx", &formatted);
    fixture.accepts("", "(0, 9)\n");
    let interface = flux_lang::interface_path(fixture.path().join("choices.flx")).unwrap();
    assert!(matches!(&interface.exports[..], [m] if
            m.member.kind == flux_lang::parser::MemberKind::Callable(1)),);
}
