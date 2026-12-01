use flux_lang::{format_source, run_source};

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
