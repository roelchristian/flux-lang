use super::specialised_arrays::{equivalent_canonical as equivalent, Outcome};
use crate::support::{reject_script, TempDir};

#[test]
fn scalar_conversion_preserves_signed_zero_and_explicit_rounding() {
    equivalent(
        r#"<< cx
value:cx := :cx -0r
id:cx := :cx (cx.conj value)
tie:cx := :cx 9007199254740993z
!^ =>
    ! print (value, id, tie)
    ! print (= (:cx 12.50d) (:cx 12.5r))
    ! print (= (:cx (/ 1q 3q)) (cx.make (:r (/ 1q 3q)) 0r))
"#,
        Outcome::Ok("(cx(-0, 0), cx(-0, -0), cx(9007199254740992, 0))\n1b\n1b\n"),
        &[],
    );
}

#[test]
fn sequence_and_dense_conversion_preserve_shape_and_view_order() {
    equivalent(
        r#"<< arr
xs:[z] := [1z -2z 3z]
empty:[r] := []
m := :cx (|: [|[1z 2z 3z] [4z 5z 6z]])
rank0 := :cx (#* [] [7z])
zero := :cx (#* [2n 0n 3n] empty)
!^ =>
    ! print (:cx xs, :cx empty)
    ! print (dim m, ,. m, arr.get [2n 2n] m)
    ! print (dim rank0, arr.get [] rank0, dim zero)
"#,
        Outcome::Ok(
            "([cx(1, 0) cx(-2, 0) cx(3, 0)], [])\n([3 2], [cx(1, 0) cx(4, 0) cx(2, 0) cx(5, 0) cx(3, 0) cx(6, 0)], cx(5, 0))\n([], cx(7, 0), [2 0 3])\n",
        ),
        &[],
    );
}

#[test]
fn invalid_domains_and_implicit_conversion_are_rejected() {
    let dir = TempDir::new("complex-conversion-reject");
    for (source, message) in [
        ("bad := :cx 1b\n", "does not satisfy num"),
        ("bad := :cx [[1z]]\n", "does not satisfy num"),
        ("bad := + (:cx 2z) 1r\n", "cannot unify r with cx"),
        ("bad := :r (:cx 4z)\n", "does not satisfy num"),
    ] {
        dir.write("test.flx", format!("{source}!^ =>\n    ! print bad\n"));
        reject_script(&dir, "test.flx", &[message]);
    }
}

#[test]
fn conversion_keeps_the_real_overflow_diagnostic() {
    equivalent(
        r#"
!^ =>
    ! print "started"
    ! print :cx (** 10z 400n)
"#,
        Outcome::Fault {
            stdout: "started\n",
            diagnostic: &["R0001", "nonfinite real result"],
        },
        &[],
    );
}

#[test]
fn cast_does_not_steal_an_adjacent_case_separator() {
    equivalent(
        r#"
cx := :cx 4z
pick/1 : ?z -> cx =>
    ?0 :cx
    ?1 z : :cx z
!^ =>
    ! print (pick (?1 3z), pick ?0)
"#,
        Outcome::Ok("(cx(3, 0), cx(4, 0))\n"),
        &[],
    );
}
