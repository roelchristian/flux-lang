use super::fixture::{rejects, Fixture};
use crate::support::script_command;
use flux_lang::{hir_eval, semantic, RuntimeOptions};

fn modes(source: &str, expected: &str) {
    Fixture::new(source).accepts("", expected);
    let parsed = crate::support::parse_historical(source).unwrap();
    let prepared = semantic::prepare(&parsed, semantic::Mode::Script, semantic::Policy::TypedOnly)
        .expect("typed HIR preparation");
    for optimize in [false, true] {
        assert_eq!(
            hir_eval::run_with_options(
                prepared.hir().unwrap(),
                RuntimeOptions {
                    optimize,
                    ..Default::default()
                },
            )
            .unwrap()
            .stdout,
            expected,
        );
    }
}

#[test]
fn checked_contextual_aliases_and_references_preserve_contracts() {
    modes(
        r#"
inc/1 : z -> z => + . 1z
next(x: z): ?z := ?1 (inc x)
bound/1 : ?z -> ?z => @>> next
all/1 : [z] -> ?[z] => @>/ next
result_next(x: z): z^s := ^1 (inc x)
bad(zero: z): z^s := ^1 (// zero 0z)
first_error : z^s := ^0 "first"
second_error : (z -> z)^s := ^0 "second"
optional_ap : ?(z -> z) -> ?z -> ?z := &@::
result_bind : (z -> z^s) -> z^s -> z^s := &@>>
traverse : (z -> ?z) -> [z] -> ?[z] := &@>/
expand(x: z): [z] := [x (inc x)]
absent : ?z := ?0
!^ =>
    ! print (@:: (?1 &inc) (?1 3z), @:: [&inc &inc] [2z 8z])
    ! print (@>> &expand [1z 3z], bound (?1 5z), bound absent, all [1z 2z])
    ! print (@>> &bad first_error, @:: second_error first_error, @>/ &result_next [5z 6z])
    ! print (@@ optional_ap ((?1 &inc), (?1 8z)), @@ result_bind (&result_next, first_error), @@ traverse (&next, [2z]))
"#,
        "(?1 4, [3 9 3 9])\n([1 2 3 4], ?1 6, ?0, ?1 [2 3])\n(err first, err second, ok [6 7])\n(?1 9, err first, ?1 [3])\n",
    );
}

#[test]
fn contextual_action_operations_remain_suspended_and_ordered() {
    modes(
        r#"
<< "act"
inc/1 : z -> z => + . 1z
give_fn(done: ()^ioerr): z -> z := &inc
give_arg(done: ()^ioerr): z := 10z
both := @:: (@: &give_fn (print "function")) (@: &give_arg (print "argument"))
one := @>> &print (act.pure 8z)
many := @>/ &print [1z 3z]
!^ =>
    ! print "constructed"
    ! print (! both)
    ! one
    saved := ! many
    ! print (# saved)
"#,
        "constructed\nfunction\nargument\n11\n8\n1\n3\n2\n",
    );
}

#[test]
fn first_class_modifiers_compose_and_preserve_partial_application() {
    modes(
        r#"
inc/1 : z -> z => + . 1z
sub/2 : z -> z -> z => -
back/2 : z -> z -> z => @>~ sub
round_trip : (z -> z -> z) -> z -> z -> z := @. &@>~ &@>~
twice(f: z -> z): z -> z := @>^ 2n f
four(f: z -> z): z -> z := twice (twice f)
rev := @>~ &sub
pending := @ rev 3z
four_more := four &inc
zero(x: z): z := // x 0z
kept := @>^ 0n &zero
thrice/1 : z -> z => @>^ (@= + 1n 2n) inc
do_not_force(x:z, y:z):z := // x y
still_pending := @ (@>~ &do_not_force) 0z
row_total/1 : array[z] -> z => +/ ,.
row_sum/1 : array[z] -> array[z] => @># 1n row_total
outer_diff := @>* &sub
!^ =>
    ! print (@ pending 8z, back 3z 8z, @@ ( @ round_trip &sub ) (7z, 2z), @ four_more 1z, @ kept 10z, thrice 10z)
    ! print (,. (row_sum (form [2n 2n] [1z 2z 3z 4z])), ,. (@@ outer_diff ((form [2n] [4z 8z]), (form [2n] [1z 2z]))))
"#,
        "(5, 5, 5, 5, 10, 13)\n([3 7], [3 2 7 6])\n",
    );
}

#[test]
fn choices_are_static_and_iteration_obeys_work_limit() {
    rejects("f/2 => @>>\n", &["concrete supported context"]);
    rejects("x := @:: (?1 .) [1z]\n", &["unify"]);
    rejects("f := @>^ -1z .\n", &["unify"]);
    rejects("f := @>^ 2n (\\(x:z) -> = x 1z)\n", &["unify"]);
    rejects("f/1 => @>~ -\n", &["needs 2 input"]);
    rejects("!{ @> 1z; };\n", &["retired I/O operator"]);
    let fixture = Fixture::new(
        "steps := @>^ 100000000000000000000000000000000000000000000n .\n!^ =>\n    ! print (@ steps 0z)\n",
    );
    assert!(fixture.cli("check", "").status.success());
    for mode in ["run-hir", ""] {
        let output = script_command(
            fixture.path(),
            Some(mode).filter(|s| !s.is_empty()),
            "main.flx",
        )
        .env("FLUX_MAX_WORK", "100")
        .output()
        .unwrap();
        assert!(output.stdout.is_empty() && !output.status.success());
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(
            diagnostic.contains("R0001") && diagnostic.contains("execution limit exhausted"),
            "{diagnostic}"
        );
    }
}

#[test]
fn compact_legacy_at_boundaries_keep_old_tokens_and_meaning() {
    let source = r#"
op/1 : b -> b => @~ .
count/1 : [z] -> n => @# .
pairing/1 : [z] -> [z] -> [(z,z)] => @*: .
identity(x: z): z := x
choose(f: z -> z, x: z): z -> z := f
!^ =>
    ! print (op 0b, count [8z], @ (pairing [1z]) [2z], @/: &choose &identity [0z] 9z)
"#;
    let output = "(1b, 1, [(1, 2)], 9)\n";
    modes(source, output);
    let formatted = crate::support::format_historical(source).unwrap();
    assert_eq!(
        crate::support::format_historical(&formatted).unwrap(),
        formatted
    );
    modes(&formatted, output);
}
