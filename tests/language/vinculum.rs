use crate::fixture::Fixture;

#[test]
fn one_rhs_feeds_nested_root_and_action_local_patterns() {
    let source = r#"
(.{name, amount := due}, (_, paid)) := (.{name := "Ada", amount := 10z, extra := 1b}, (99z, 8z))
compute := !^ =>
    ! print "once"
    (7z, 9z)
!^ =>
    (a, b) := ^? ! compute
    .{residual := net} := .{residual := - due paid}
    ! print (name, net, a, b)
"#;
    let fixture = Fixture::canonical(source);
    for mode in ["", "run-hir"] {
        fixture.accepts(mode, "once\n(Ada, 2, 7, 9)\n");
    }
    let formatted = flux_lang::format_source(source).unwrap();
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    Fixture::canonical(&formatted).accepts("run-hir", "once\n(Ada, 2, 7, 9)\n");
}

#[test]
fn destructured_values_can_feed_explicit_module_exports() {
    let fixture =
        Fixture::canonical("<< \"values.flx\" : values\n!^ =>\n    ! print (values.a, values.b)\n");
    fixture.write(
        "values.flx",
        "(left, right) := (3z, 5z)\na : z := left\nb : z := right\n>> a b\n",
    );
    fixture.accepts("run-hir", "(3, 5)\n");
}

#[test]
fn bad_shapes_refutable_patterns_and_duplicate_names_are_rejected() {
    for (source, expected) in [
        ("(a, b) := (1z, 2z, 3z)", "cannot unify"),
        (".{missing} := .{present := 1z}", "missing"),
        ("(?1 x, _) := (?1 1z, ())", "irrefutable"),
        ("(a, a) := (1z, 2z)", "duplicate destructuring binder"),
        ("a := 0z\n(a, b) := (1z, 2z)", "duplicate binding"),
        (".{x := a, x := b} := .{x := 0z}", "unique field"),
    ] {
        let actual = Fixture::canonical(source).cli("check", "");
        let error = String::from_utf8_lossy(&actual.stderr);
        assert!(
            !actual.status.success() && error.contains(expected),
            "{source}: {error}"
        );
    }
}

#[test]
fn dependent_and_contextual_generators_bind_once_at_the_existing_stage() {
    let source = r#"
pairs := [+ a b ; (a, b): [(1z, 2z) (3z, 4z)]]
nested := [(a, b, c) ; (a, b): [(1z, 2z)], .{value := c}: [.{value := + a b, extra := 0z}]]
optional : ?z := context[+ a b ; (a, b): ?1 (2z, 3z)]
none : ?(z, z) := ?0
absent : ?z := context[// a b ; (a, b): none]
!^ =>
    ! print (pairs, nested, optional, absent)
"#;
    let fixture = Fixture::canonical(source);
    for mode in ["", "run-hir"] {
        fixture.accepts(mode, "([3 7], [(1, 2, 3)], ?1 5, ?0)\n");
    }
}

#[test]
fn stream_binding_is_inside_the_demanded_generator_callback() {
    let source = r#"
<< stream
source := stream.from [(6z, 2z) (1z, 0z)]
mapped := stream[// numerator denominator ; (numerator, denominator): source]
first := stream.collect ([: 1n mapped)
!^ =>
    ! print first
"#;
    let fixture = Fixture::canonical(source);
    for mode in ["", "run-hir"] {
        fixture.accepts(mode, "[3]\n");
    }
}

#[test]
fn tacit_arity_reads_generator_source_but_not_its_wildcards() {
    let source = "inc_first => [+ x 1z ; (x, _): $2]\n!^ =>\n    ! print inc_first () [(2z, 0z)]\n";
    Fixture::canonical(source).accepts("run-hir", "[3]\n");
}

#[test]
fn dense_vector_bindings_preserve_division_shape_and_evaluate_once() {
    let source = r#"
[|b c d] := / [|6q 8q 10q] 2q
compute := !^ =>
    ! print "once"
    14q
!^ =>
    [|p _] := / [|(^? ! compute) 8q] 2q
    [|only] := [|11z]
    ! print (b, c, d, p, only)
"#;
    let fixture = Fixture::canonical(source);
    for mode in ["", "run-hir"] {
        fixture.accepts(mode, "once\n(3, 4, 5, 7, 11)\n");
    }
    let formatted = flux_lang::format_source(source).unwrap();
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    Fixture::canonical(&formatted).accepts("run-hir", "once\n(3, 4, 5, 7, 11)\n");
}

#[test]
fn shaped_callable_parameters_and_module_exports_admit_dense_vector_bindings() {
    let fixture =
        Fixture::canonical("<< \"values.flx\" : values\n!^ =>\n    ! print values.split [|2z 3z]\n    ! print (values.a, values.b)\n");
    fixture.write(
        "values.flx",
        "split(xs: [|z | 2]): (z, z) := =>\n    [|x y] := xs\n    (x, y)\n[|left right] := [|5z 7z]\na : z := left\nb : z := right\n>> split a b\n",
    );
    fixture.accepts("run-hir", "(2, 3)\n(5, 7)\n");
}

#[test]
fn unproved_rank_or_width_is_rejected_without_a_runtime_match() {
    for (source, expected) in [
        ("[|a b] := [|1z 2z 3z]", "statically known rank-one extent"),
        ("[|a b] := [|[1z 2z]]", "statically known rank-one extent"),
        ("[|a b] := #*[] [1z]", "statically known rank-one extent"),
        ("[|a b] := [1z 2z]", "cannot unify"),
        ("[|a a] := [|1z 2z]", "duplicate destructuring binder"),
        ("[|] := #*[0] []", "at least one binding"),
        (
            "split(xs: [|z]): (z, z) := =>\n    [|x y] := xs\n    (x, y)",
            "statically known rank-one extent",
        ),
    ] {
        let result = Fixture::canonical(source).cli("check", "");
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && error.contains(expected),
            "{source}: {error}"
        );
    }
}
