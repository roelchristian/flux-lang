use flux_lang::{format_source, run_source};

#[test]
fn formatter_preserves_lift_suffix_and_compact_prefix_application() {
    let source = r#"
add(a:z,b:z):z := + a b
identity(x:z):z := x
saved := &identity
apply := (&add@)
!^ =>
    ! print (add@saved 7z 2z, add@(&identity) 7z 2z, add@@ &add (3z,4z) 2z)
    ! print (add@  [1z 2z] [3z], @@ apply ([1z 2z],[3z]))
    ! print (+@ [1z] [2z], *@ [3z] [4z])
"#;
    let formatted = format_source(source).unwrap();
    for spelling in ["(&add@)", "add@ [", "+@ [", "*@ ["] {
        assert!(formatted.contains(spelling), "{spelling}: {formatted}");
    }
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    for source in [source, &formatted] {
        assert_eq!(
            run_source(source).unwrap().stdout,
            "(9, 9, 9)\n([4 5], [4 5])\n([3], [12])\n"
        );
    }
}
