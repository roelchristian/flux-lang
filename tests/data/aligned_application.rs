use super::specialised_arrays::{equivalent_canonical as equivalent, Outcome};
use crate::support::{reject_script, TempDir};

#[test]
fn aligned_sequences_preserve_order_and_heterogeneous_callback_types() {
    equivalent(
        r#"
describe(a:z,b:s,c:b):(z,s,b) := (a,b,c)
!^ =>
    ! print (@:2 + [1z 2z] [10z 20z])
    ! print (@::2 + [1z 2z] [10z 20z])
    ! print (@:3 describe [1z 2z] ["one" "two"] [1b 0b])
"#,
        Outcome::Ok("[11 22]\n[11 21 12 22]\n[(1, one, 1b) (2, two, 0b)]\n"),
        &[],
    );
}

#[test]
fn aligned_sequences_validate_lengths_before_callbacks_and_skip_empty_inputs() {
    let divide = "divide(a:z,b:z):z := // a b\n";
    equivalent(
        &format!("{divide}!^ =>\n    ! print (@:2 divide [] [])\n"),
        Outcome::Ok("[]\n"),
        &[],
    );
    equivalent(
        &format!("{divide}!^ =>\n    ! print (@:2 divide [1z 2z] [0z])\n"),
        Outcome::fault("", &["aligned application requires equal sequence lengths"]),
        &[],
    );
}

#[test]
fn dense_alignment_broadcasts_trailing_axes_and_uses_logical_view_order() {
    equivalent(
        r#"
<< arr
sum3(a:z,b:z,c:z):z := + (+ a b) c
matrix := [|[1z 2z 3z] [4z 5z 6z]]
column := [|[10z] [20z] [30z]]
row := [|100z 200z]
out := @:3 sum3 (|: matrix) column row
!^ =>
    ! print (#. out, ,. out, arr.get [3n 2n] out)
"#,
        Outcome::Ok("([3 2], [111 214 122 225 133 236], 236)\n"),
        &[],
    );
}

#[test]
fn aligned_arrays_validate_broadcast_before_callback_and_skip_zero_cells() {
    let divide = "divide(a:z,b:z):z := // a b\n";
    equivalent(
        &format!("{divide}empty:[|z | 2 0] := [|[] []]\n!^ =>\n    ! print (#. (@:2 divide empty [|0z]))\n"),
        Outcome::Ok("[2 0]\n"),
        &[],
    );
    equivalent(
        &format!("{divide}!^ =>\n    ! print (@:2 divide [|0z 0z] [|0z 0z 0z])\n"),
        Outcome::fault("", &["incompatible trailing axes for array broadcasting"]),
        &[],
    );
}

#[test]
fn aligned_application_rejects_mixed_and_lazy_sources() {
    for (tag, script) in [
        ("mixed", "bad := @:2 + [1z] [|1z]"),
        (
            "stream",
            "<< stream\na := stream.from [1z]\nbad := @:2 + a a",
        ),
    ] {
        let source = format!("{script}\n!^ =>\n    ! print bad\n");
        let temp = TempDir::with_script(tag, "test.flx", &source);
        reject_script(
            &temp,
            "test.flx",
            &["aligned application requires either all sequences or all dense arrays"],
        );
    }
}

#[test]
fn aligned_action_values_remain_suspended_and_force_in_row_order() {
    equivalent(
        r#"
make(a:z,b:z):!z := ! =>
    emitted := ! print (a,b)
    + a b
pending := @:2 make [1z 2z] [10z 20z]
!^ =>
    ! print "constructed"
    result := ! (@// pending)
    ! print result
"#,
        Outcome::Ok("constructed\n(1, 10)\n(2, 20)\n[11 22]\n"),
        &[],
    );
}

#[test]
fn aligned_map_accepts_a_callable_that_returns_its_remaining_stage() {
    equivalent(
        r#"
curried(a:z): z -> z := \ b -> + a b
mapper := &curried
!^ =>
    ! print (@:2 mapper [1z 2z] [10z 20z])
"#,
        Outcome::Ok("[11 22]\n"),
        &[],
    );
}
