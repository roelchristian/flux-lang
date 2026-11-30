use flux_lang::{check_source, run_source_with_options, RuntimeOptions};

fn modes(source: &str, expected: &str) {
    for optimize in [false, true] {
        let output = run_source_with_options(
            source,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .expect("check and run canonical source");
        assert_eq!(output.stdout, expected);
    }
}

#[test]
fn compact_composed_actions_remain_suspended_until_execution() {
    modes(
        r#"raw : !(z^s) := ! =>
    notice := ! print "result"
    ^1 4z
wrapped : !<z^s> := !< raw
unwrapped : !(z^s) := !> wrapped
op : !(?z) := ! =>
    notice := ! print "optional"
    ?1 9z
opt : !<?z> := !< op
!^ =>
    ! print "force"
    ! print (! wrapped)
    ! print (! unwrapped)
    ! print (! opt)
"#,
        "force\nresult\nok 4\nresult\nok 4\noptional\n?1 9\n",
    );
}

#[test]
fn applicative_arity_keeps_order_and_fixed_context() {
    modes(
        r#"tri(x:z, y:z, k:z): z := + (* x y) k
a : ?z := @::2 + (@1 2z) (@1 3z)
b := @::3 tri [1z 2z] [10z 20z] [100z 200z]
sum/2 : ?z -> ?z -> ?z => @::2 + $1 $2
!^ =>
    ! print a
    ! print b
    ! print sum (?1 3z) (?1 4z)
"#,
        "?1 5\n[110 210 120 220 120 220 140 240]\n?1 7\n",
    );
}

#[test]
fn composed_and_lift_diagnostics_reject_mismatched_shapes() {
    for syntax in [
        "bad : !<z> := ! =>\n    1z\n",
        "bad := !< (! =>\n    1z\n)\n",
        "bad := !> 1z\n",
        "bad := @::1 + (?1 1z)\n",
        "bad := @::2 + (?1 1z) [2z]\n",
    ] {
        assert!(check_source(syntax).is_err(), "{syntax}");
    }
}

#[test]
fn lifting_composed_actions_skips_later_forces_after_typed_failure() {
    modes(
        r#"left : !<z^s> := !< (! =>
    notice := ! print "left"
    ^0 "first"
)
right : !<z^s> := !< (! =>
    notice := ! print "right"
    ^0 "second"
)
plan := @::2 + left right
!^ =>
    ! print "ready"
    ! print (! plan)
"#,
        "ready\nleft\nerr first\n",
    );
}

#[test]
fn nary_lift_admits_abstract_applicative_evidence() {
    modes(
        r#"lift/3 : (z -> z -> z) -> ~m[z] -> ~m[z] -> ~m[z] | applicative ~m =>
    @::2 $1 $2 $3
!^ =>
    ! print lift &+ (?1 5z) (?1 2z)
    ! print lift &- [5z 7z] [1z 3z]
"#,
        "?1 7\n[4 2 6 4]\n",
    );
}
