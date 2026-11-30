use flux_lang::{
    format_source, format_source_with_syntax, run_source, run_source_with_syntax, SyntaxPolicy,
};

#[test]
fn canonical_formatter_distinguishes_named_derivatives_from_plain_punctuation() {
    let source = r#"
delta(a:q,b:q): q := - a b
apply_one(f:z -> z,x:z): z := @ f x
ref := &delta\
m := #* [2n 2n] [8q 4q 2q 1q]
!^ =>
    ! print (delta / 8q 4q 1q, apply_one \ y -> + y 1z 6z)
    ! print (delta/  [8q 4q 1q], @ ref [8q 4q 1q], ,. (delta\[1] m))
"#;
    let formatted = format_source(source).unwrap();
    for spelling in [
        "delta /",
        r"apply_one \",
        "delta/ [",
        r"&delta\",
        r"delta\[1]",
    ] {
        assert!(formatted.contains(spelling), "{spelling:?}: {formatted}");
    }
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    for source in [source, &formatted] {
        assert_eq!(
            run_source(source).unwrap().stdout,
            "(1, 7)\n(?1 3, [8 4 3], [8 4 6 3])\n"
        );
    }
}

#[test]
fn historical_formatter_keeps_compact_division_and_lambda_application() {
    let source = r#"
minus_pair(x,y:q):q := - x y;
adapt(f:z->z,x:z):z := @ f x;
!^{ ! print (minus_pair/ 8q 4q 1q, adapt\ y -> + y 1z 6z); };
"#;
    let syntax = SyntaxPolicy::Historical;
    let formatted = format_source_with_syntax(source, syntax).unwrap();
    assert!(formatted.contains("minus_pair / 8q"), "{formatted}");
    assert!(formatted.contains("adapt \\ y ->"), "{formatted}");
    assert_eq!(
        format_source_with_syntax(&formatted, syntax).unwrap(),
        formatted,
    );
    for source in [source, &formatted] {
        assert_eq!(
            run_source_with_syntax(source, syntax).unwrap().stdout,
            "(1, 7)\n"
        );
    }
}
