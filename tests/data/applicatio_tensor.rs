//! Direct N-ary tensor application, with independently known fixture outputs.
use super::specialised_arrays::{equivalent_canonical as equivalent, Outcome};

#[test]
fn rank_frames_broadcast_without_stacking_and_keep_rank_zero_cells() {
    equivalent(
        r#"<< arr
f(a: [|z], b: [|z], c: [|z]): z := + (+ (+/ ,. a) (+/ ,. b)) (+/ ,. c)
a := [|[1z 2z] [3z 4z]]
b := [|10z]
c := [|[100z 200z]]
joined : [|z | 1 2] := @:[1 0 0] f a b c
g(x: [|z], y: [|z], w: [|z]): [|z] := x
boxed := @:[1 0 0] g a b c
!^ =>
    ! print ,. joined
    ! print arr.shape boxed
    ! print (,. (arr.get [1n 1n] boxed), ,. (arr.get [1n 2n] boxed))
"#,
        Outcome::Ok("[113 217]\n[1 2]\n([1 2], [3 4])\n"),
        &[],
    );
}

#[test]
fn rank_broadcast_shape_is_admitted_before_callback_and_empty_frames_skip_calls() {
    equivalent(
        r#"zero(x: [|z], y: [|z], z: [|z]): z := // 1z 0z
empty : [|z | 0 2] := #* [0n 2n] []
!^ =>
    ! print ,. (@:[1 0 0] zero empty [|1z] [|1z])
    ! print ,. (@:[1 0 0] zero [|[1z] [2z]] [|1z 2z 3z] [|1z])
"#,
        Outcome::Fault {
            stdout: "[]\n",
            diagnostic: &["incompatible trailing axes"],
        },
        &[],
    );
}

#[test]
fn cartesian_shapes_concatenate_and_last_source_varies_fastest() {
    equivalent(
        r#"<< arr
digits(x: z, y: z, w: z): z := + (* 100z x) (+ (* 10z y) w)
a := [|1z 2z]
b := |: [|[3z 4z]]
c := [|5z 6z]
out : [|z | 2 2 1 2] := @*:3 digits a b c
!^ =>
    ! print arr.shape out
    ! print ,. out
    ! print ,. (@*:2 + (#* [] [1z]) b)
"#,
        Outcome::Ok("[2 2 1 2]\n[135 136 145 146 235 236 245 246]\n[4 5]\n"),
        &[],
    );
}

#[test]
fn wide_rank_and_cartesian_forms_work_in_reusable_tacit_bodies() {
    equivalent(
        r#"items(a: [|z], b: [|z], c: [|z]): n := + (+ (# ,. a) (# ,. b)) (# ,. c)
ranked/3 => @:[1 0 1] items $1 $2 $3
pairwise/2 => @*:2 - $1 $2
!^ =>
    ! print ,. (ranked [|[1z 2z]] [|4z 5z] [|[6z 7z 8z]])
    ! print ,. (pairwise [|1z 2z] [|3z 4z])
"#,
        Outcome::Ok("[6 6]\n[-2 -3 -1 -2]\n"),
        &[],
    );
}
