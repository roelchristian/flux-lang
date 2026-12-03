use super::fixture::{rejects, Fixture};

#[test]
fn ordinary_tacit_and_reference_forms_are_first_class_functions() {
    Fixture::new(
        r#"
<< "str"
inc(x:z):z := + x 1z
twice(x:z):z := * x 2z
plus(x,y:z):z := + x y

ordinary := @. &twice &inc
same := @. &. &.
pair := @, &inc &twice
product := @& &inc &str.trim
tacitpair := (& =>
    @, inc twice
)
tacitproduct := (& =>
    @& inc str.trim
)
curried := @. &plus &inc
swap := (& =>
    2: @, $2 $1
)
compose := &@.
compose_result := @@ compose (&twice,&inc)
pair_first := @ &@, &inc
product_first := @ &@& &inc
from_pair := @ pair_first &twice
from_product := @ product_first &str.trim
!^ =>
    ! print (@ ordinary 3z,@ compose_result 4z,@ (@ curried 3z) 5z)
    ! print (@ same 7z,@ same "flux")
    ! print (@ pair 4z,@ tacitpair 4z,@ from_pair 4z)
    ! print (@ product (4z,"  star  "),@ tacitproduct (4z,"  star  "),@ from_product (4z,"  star  "))
    ! print @@ swap (1z,"word")
"#,
    )
    .accepts("", "(8, 10, 9)\n(7, flux)\n((5, 8), (5, 8), (5, 8))\n((5, star), (5, star), (5, star))\n(word, 1)\n");
}

#[test]
fn construction_evaluates_operands_once_in_caller_effect_order() {
    Fixture::new(
        r#"
inc(x:z):z := + x 1z
make(label:s):!((z->z)^ioerr) :=
    (! =>
        (^ =>
            ^? ! print label
            &inc
        )
    )
!^ =>
    composed := @. (^? ! make "left") (^? ! make "right")
    paired := @, (^? ! make "pair-left") (^? ! make "pair-right")
    product := @& (^? ! make "product-left") (^? ! make "product-right")
    ! print "ready"
    ! print (@ composed 3z,@ composed 5z)
    ! print @ paired 6z
    ! print @ product (7z,8z)
"#,
    )
    .accepts(
        "",
        "left\nright\npair-left\npair-right\nproduct-left\nproduct-right\nready\n(5, 7)\n(7, 7)\n(8, 9)\n",
    );
}

#[test]
fn callbacks_are_delayed_and_keep_each_combinators_application_order() {
    for (operator, input, first_failure) in [
        ("@.", "7z", "division by zero"),
        ("@,", "7z", "cannot unwrap ?0"),
        ("@&", "(7z,8z)", "cannot unwrap ?0"),
    ] {
        let script = format!(
            r#"
left(x:z):z := ?! (.: 2n [x])
right(x:z):z := // x 0z
combined := {operator} &left &right
!^ =>
    ! print "constructed"
    ! print @ combined {input}
"#
        );
        let fixture = Fixture::new(&script);
        assert!(fixture.cli("check", "").status.success());
        for mode in ["", "run-hir"] {
            let out = fixture.cli(mode, "");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success(), "{operator}: {stderr}");
            assert_eq!(out.stdout, b"constructed\n", "{operator}: {stderr}");
            assert!(stderr.contains(first_failure), "{operator}: {stderr}");
        }
    }
}

#[test]
fn lexical_compatibility_and_formatting_preserve_the_surface() {
    const SOURCE: &str = r#"
inc(x:z):z := + x 1z
twice(x:z):z := * x 2z
container := .{fn := &inc}
slot := (&twice,&inc)
keep := @, &. &.
parallel := @& &inc &twice
!^ =>
    ! print (@ &inc 4z, @ (.fn container) 6z, @ (.1 slot) 5z)
    ! print (@ keep 4z,@ parallel (2z,4z))
"#;
    const STDOUT: &str = "(5, 7, 10)\n((4, 4), (3, 8))\n";
    Fixture::new(SOURCE).accepts("", STDOUT);
    let formatted = flux_lang::format_source(SOURCE).unwrap();
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    let tokens = |source| {
        flux_lang::lexer::lex(source)
            .unwrap()
            .into_iter()
            .map(|token| token.text)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        tokens("@&f @&. @(& =>\n    .\n) @&,. @& &f &g @, f g @,. @.field @.1"),
        [
            "@&", "f", "@&", ".", "@", "(", "&", "=>", ".", ")", "@&", ",.", "@&", "&", "f", "&",
            "g", "@,", "f", "g", "@,", ".", "@.", "field", "@.1",
        ]
    );
    assert_eq!(tokens(&formatted), tokens(SOURCE));
    Fixture::new(&formatted).accepts("", STDOUT);
}

#[test]
fn product_requires_an_exact_pair_and_expansive_operands_stay_monomorphic() {
    rejects("f := @& &. &.\nbad := @ f (1z,2z,3z)", &["cannot unify"]);
    rejects("f := (& =>\n    2: @& . .\n)", &["requires unary input"]);
    rejects("f := @, &.", &["missing operand 2 of 2"]);
    rejects("f := (& =>\n    @& .\n)", &["expected tacit operand"]);
    rejects(
        r#"
make(u: ()) := &.
unshared := @. (make ()) &.
a := @ unshared 1z
b := @ unshared "text"
"#,
        &["cannot unify"],
    );
}

#[test]
fn aligned_application_counts_are_lexical_in_source_tacit_and_formatting() {
    const SOURCE: &str = r#"
plus(x:z,y:z):z := + x y
sum_pairs => @:2 plus _ _
next(zs:[z]):[z] := @:2 + zs [1z 1z]
!^ =>
    ! print (@:2 plus [2z 3z] [10z 20z])
    ! print (sum_pairs [2z 3z] [10z 20z])
    ! print (next [6z 7z])
"#;
    const STDOUT: &str = "[12 23]\n[12 23]\n[7 8]\n";
    let formatted = flux_lang::format_source(SOURCE).unwrap();
    assert!(formatted.contains("@:2 plus"));
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    Fixture::new(SOURCE).accepts("", STDOUT);
    Fixture::new(&formatted).accepts("", STDOUT);

    for spelling in ["@:1", "@:64", "@:2n", "@:99999999999999999999999"] {
        rejects(
            &format!("bad := {spelling} + [1z] [2z]"),
            &["unsuffixed arity from 2 to 63", "after `@:`"],
        );
    }
    rejects("bad := @:2 + [1z]", &["missing operand 3 of 3", "@:2"]);
}
