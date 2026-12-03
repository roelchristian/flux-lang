use super::fixture::{rejects_canonical, Fixture};

#[test]
fn combined_force_propagates_once_and_stops_on_typed_failure() {
    Fixture::canonical(
        r#"
read(label:s, ok:b): !(z^s) := ! =>
    ignored := ! print label
    ? ok (^1 7z) (^0 "missing")

job(ok:b): !(z^s) := !^ =>
    x := !^ (read "read" ok)
    ignored := ! print x
    + x 1z

!^ =>
    ! print (! (job 1b))
    ! print (! (job 0b))
"#,
    )
    .accepts("", "read\n7\nok 8\nread\nerr missing\n");
}

#[test]
fn optional_projection_crosses_only_marked_boundaries() {
    Fixture::canonical(
        r#"
present := .{customer := ?1 .{address := ?1 .{city := "Makati", postal := ?1 1200z}}}
absent : .{customer:? .{address:? .{city:s, postal:?z}}} := .{customer := ?0}
city => .customer?.address?.city
get := &.customer?.address?.postal
!^ =>
    ! print (city present, city absent, @ get present)
    ! print (@: .customer?.address?.city [present absent])
"#,
    )
    .accepts("", "(?1 Makati, ?0, ?1 ?1 1200)\n[?1 Makati ?0]\n");
}

#[test]
fn rejects_a_pure_force_and_nonoptional_marked_field() {
    rejects_canonical(
        "pending := ! =>\n    3z\nx := !^ pending\n",
        &["only legal inside an action block"],
    );
    rejects_canonical(
        "x := .outer?.value .{outer := .{value := 3z}}\n",
        &["cannot unify"],
    );
}
