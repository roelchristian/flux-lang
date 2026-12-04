//! Formatting must preserve significant punctuation, reach a fixed point, and
//! retain the observable semantics of the authored source.
use flux_lang::{format_source, run_source};

fn assert_round_trip(source: &str, spellings: &[&str], expected: &str) {
    let formatted = format_source(source).expect("format source");
    for spelling in spellings {
        assert!(formatted.contains(spelling), "{spelling:?}: {formatted}");
    }
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    for source in [source, &formatted] {
        let result = run_source(source).expect("execute formatter witness");
        assert_eq!(result.status, 0);
        assert_eq!(result.stdout, expected);
    }
}

#[test]
fn named_derivatives_remain_distinct_from_plain_punctuation() {
    assert_round_trip(
        r#"
delta(a:q,b:q): q := - a b
apply_one(f:z -> z,x:z): z := @ f x
ref := &delta\
m := #* [2n 2n] [8q 4q 2q 1q]
!^ =>
    ! print (delta / 8q 4q 1q, apply_one \ y -> + y 1z 6z)
    ! print (delta/  [8q 4q 1q], @ ref [8q 4q 1q], ,. (delta\[1] m))
"#,
        &[
            "delta /",
            r"apply_one \",
            "delta/ [",
            r"&delta\",
            r"delta\[1]",
        ],
        "(1, 7)\n(?1 3, [8 4 3], [8 4 6 3])\n",
    );
}

#[test]
fn lift_suffix_and_compact_prefix_application_preserve_meaning() {
    assert_round_trip(
        r#"
add(a:z,b:z):z := + a b
identity(x:z):z := x
saved := &identity
apply := (&add@)
!^ =>
    ! print (add@saved 7z 2z, add@(&identity) 7z 2z, add@@ &add (3z,4z) 2z)
    ! print (add@  [1z 2z] [3z], @@ apply ([1z 2z],[3z]))
    ! print (+@ [1z] [2z], *@ [3z] [4z])
"#,
        &["(&add@)", "add@ [", "+@ [", "*@ ["],
        "(9, 9, 9)\n([4 5], [4 5])\n([3], [12])\n",
    );
}
