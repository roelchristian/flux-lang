use super::fixture::{rejects, Fixture};

#[test]
fn power_and_square_root_share_direct_and_reified_evidence() {
    Fixture::new(
        r#"
<< "math" : m
power(x:~a,k:n):~a | num ~a := ** x k
root:q->r := &m.sqrt
roots:array[q]->array[r] := (& =>
    @. m.sqrt .
)
!^ =>
    ! print (** 2 8, @@ &** (3z, 2n))
    ! print (power 1.20d 2,power (/ 2q 3q) 3)
    ! print (,. (** (form [2] [2z 3z]) 2),** 2z [1n 2n])
    ! print (m.sqrt 81, @ root 25q, ,. (@ roots (form [2] [4q 9q])), @ &m.sqrt 36q)
"#,
    )
    .accepts(
        "",
        "(256, 9)\n(1.4400, 8/27)\n([4 9], [2 4])\n(9, 5, [2 3], 6)\n",
    );
}

#[test]
fn zip_is_positional_checked_and_keeps_empty_context() {
    Fixture::new(
        r#"
empty:[(z,s)] := *. [] []
zipper:[z]->[s]->[(z,s)] := &*.
!^ =>
    ! print (*. [1z 1z] ["x" "y"], @@ zipper ([1z 1z], ["x" "y"]))
    ! print (empty,@@&*. ([2z],["z"]),@@ zipper ([9z],["w"]))
"#,
    )
    .accepts(
        "",
        "([(1, x) (1, y)], [(1, x) (1, y)])\n([], [(2, z)], [(9, w)])\n",
    );

    for spelling in ["*.", "@@ &*."] {
        let operands = if spelling == "*." {
            "[1z] [2z 3z]"
        } else {
            "([1z], [2z 3z])"
        };
        let source = format!("!^ =>\n    ! print {spelling} {operands}");
        let fixture = Fixture::new(&source);
        assert!(fixture.cli("check", "").status.success());
        for mode in ["", "run-hir"] {
            let out = fixture.cli(mode, "");
            assert!(out.stdout.is_empty() && !out.status.success());
            assert!(String::from_utf8_lossy(&out.stderr).contains("zip requires equal lengths"));
        }
    }
}

#[test]
fn caret_types_and_old_compact_star_boundaries_keep_their_meaning() {
    const SOURCE: &str = r#"
record := .{value:=7z}
pair := (3z,5z)
square := (& =>
    @* * . .
)
checked(x:z):z^?s := (^ =>
    (? =>
        = x 0 : ^: ?1 "zero"
        _ : ** x 2
    )
)
!^ =>
    ! print (* .value record 2z,* .1 pair 3z,* .. 1z 3z 2z,* */ [2z 3z] 2z)
    ! print (@ square 3z,(^= checked 4z =>
        _ : 0z
    ))
"#;
    const EXPECTED: &str = "(14, 9, [2 4 6], 12)\n(9, 16)\n";
    Fixture::new(SOURCE).accepts("", EXPECTED);
    let formatted = flux_lang::format_source(SOURCE).unwrap();
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    Fixture::new(&formatted).accepts("", EXPECTED);
}

#[test]
fn qualified_square_root_stays_native_and_power_requires_natural_exponents() {
    rejects("x := math.sqrt 4q", &["math.sqrt"]);
    rejects("x := ** 2z 3z", &["n", "z"]);
    rejects("x := ^ 2z 3z", &["legacy builtin", "**"]);
}
