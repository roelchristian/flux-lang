use super::specialised_arrays::{equivalent_canonical as equivalent, Outcome};
use crate::support::{reject_script, TempDir};

#[test]
fn explicit_sequence_materialization_reuses_checked_stream_and_dense_operations() {
    equivalent(
        r#"
<< arr
<< stream
collect : stream[z] -> [z] := &:[]
ravel : [|z] -> [z] := &:[]
src := [: 3n (stream.repeat 8z)
dense := |: [|[1z 2z 3z] [4z 5z 6z]]
!^ =>
    ! print (:[] src, stream.collect src, @ collect src)
    ! print (:[] dense, arr.ravel dense, @ ravel dense)
"#,
        Outcome::Ok("([8 8 8], [8 8 8], [8 8 8])\n([1 4 2 5 3 6], [1 4 2 5 3 6], [1 4 2 5 3 6])\n"),
        &[],
    );
}

#[test]
fn stream_materialization_preserves_demand_and_replay() {
    equivalent(
        r#"
<< stream
unsafe(x:z):z := // 8z x
plan := @: unsafe (stream.from [4z 2z 0z])
!^ =>
    ! print (:[] ([: 0n plan), :[] ([: 2n plan), :[] ([: 2n plan))
"#,
        Outcome::Ok("([], [2 4], [2 4])\n"),
        &[],
    );
}

#[test]
fn table_materialization_preserves_schema_stable_order_and_ordinary_sources() {
    equivalent(
        r#"
<< query
row :: { account:z, amount:z }
rows:#row := #[row {account:=2z, amount:=21z} row {account:=1z, amount:=11z} row {account:=2z, amount:=22z}]
plan := >: .account (query.from rows)
terminal : query[row] -> #row := &#:
!^ =>
    ! print (.amount (#: plan), .amount (query.run plan), .amount (@ terminal plan))
    ! print (.amount (#: (:# rows)), .amount (#: .{amount := [7z 8z]}))
"#,
        Outcome::Ok("([11 21 22], [11 21 22], [11 21 22])\n([21 11 22], [7 8])\n"),
        &[],
    );
}

#[test]
fn query_terminal_does_not_hide_an_upstream_failure() {
    for terminal in ["#:", "query.run"] {
        equivalent(
            &format!(
                r#"
<< query
row :: {{ value:z }}
rows:#row := #[row {{value:=0z}}]
keep(r:row):b := = (// 1z (.value r)) 1z
plan := query.limit 0n (?: keep (query.from rows))
!^ =>
    ! print "before"
    ! print (# ({terminal} plan))
"#
            ),
            Outcome::fault("before\n", &["division by zero"]),
            &[],
        );
    }
}

#[test]
fn explicit_sequence_materialization_is_not_a_conversion_for_other_collections() {
    let fixture = TempDir::with_script(
        "conversio-unsupported",
        "test.flx",
        "!^ =>\n    ! print (:[] [1z])\n",
    );
    reject_script(
        &fixture,
        "test.flx",
        &[":[] expects a checked stream or dense array"],
    );
}
