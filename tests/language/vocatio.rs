use super::fixture::Fixture;
use crate::support::canonical_flux;
use std::process::Output;

fn canonical(fixture: &Fixture, mode: &str, optimize: &str) -> Output {
    let mut command = canonical_flux();
    if !mode.is_empty() {
        command.arg(mode);
    }
    command
        .current_dir(fixture.path())
        .env("FLUX_OPTIMIZE", optimize)
        .arg("main.flx")
        .output()
        .unwrap()
}

fn verifies(fixture: &Fixture, expected: &str) {
    for mode in ["check", "hir", "", "run-hir"] {
        for optimise in ["0", "1"] {
            let output = canonical(fixture, mode, optimise);
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success() && error.is_empty(),
                "{mode}: {error}"
            );
            match mode {
                "check" => assert!(output.stdout.is_empty()),
                "hir" => assert!(String::from_utf8_lossy(&output.stdout).contains("HirProgram")),
                _ => assert_eq!(output.stdout, expected.as_bytes(), "{mode}"),
            }
        }
    }
}

#[test]
fn ordinary_function_construction_generalizes_and_exports_at_lexical_arity() {
    let fixture = Fixture::new(
        r#"<< "./ops.flx" : ops
use_local(n: z): z :=
    prior := later n
    later/1 := @. &ops.after &ops.after
    prior
!^ =>
    ! print (ops.after 3z, @@ &ops.back (2z, 7z), @ (ops.residual 3z) 4z, use_local 1z)
    ! print (ops.same 7z, ops.same "identity")
"#,
    );
    fixture.write(
        "ops.flx",
        r#">> (after, back, residual, same)
sq : z -> z => * . .
inc : z -> z => + . 1z
create(x: z): z -> z -> z := \a -> \b -> + x (+ a b)
after/1 : z -> z := @. &sq &inc
back/2 : z -> z -> z := @>~ &-
residual/1 : z -> z -> z := create 10z
same/1 : ~a -> ~a := @. . .
"#,
    );
    verifies(&fixture, "(16, 5, 17, 25)\n(7, identity)\n");
}

#[test]
fn function_producing_rhs_is_neither_constructed_early_nor_skips_operands() {
    let fixture = Fixture::new(
        r#"create(x: z): z -> () -> z :=
    invalid := // x 0z
    \y -> \u -> + invalid y
force/2 : z -> () -> z := create 5z
!^ =>
    held := @ &force 7z
    ! print "partial value constructed"
    result := force 7z (^? ! print "last operand evaluated")
    ! print result
"#,
    );
    let check = canonical(&fixture, "check", "0");
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    for optimise in ["0", "1"] {
        for mode in ["", "run-hir"] {
            let output = canonical(&fixture, mode, optimise);
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(
                !output.status.success() && error.contains("division by zero"),
                "{mode}: {error}"
            );
            assert_eq!(
                output.stdout, b"partial value constructed\nlast operand evaluated\n",
                "{mode}"
            );
        }
    }
}

#[test]
fn ordinary_rhs_rejections_are_type_errors_with_the_authored_rhs_span() {
    for body in ["1z", "? 1b (\\(a: z) -> a) (\\(a: z) -> a)"] {
        let fixture = Fixture::new(&format!("bad/2 := {body}\n"));
        let out = canonical(&fixture, "check", "0");
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{body}");
        assert!(
            error.contains("main.flx:1:") && error.contains(body) && error.contains('^'),
            "{error}"
        );
        assert!(!error.contains("right-hand side must"), "{error}");
    }
}

#[test]
fn registry_roles_are_consistent_across_named_anonymous_and_import_aliased_tacit_bodies() {
    let fixture = Fixture::new(
        r#"<< "opt" : maybe
<< "res"
<< "stream"
<< "arr"
<< "./opt.flx" : opt
square : z -> z => * . .
named : ?z -> ?z => maybe.map square
compact : ?z -> ?z := &(maybe.map square)
offside : ?z -> ?z := & =>
    maybe.map square
two_inputs/2 : () -> ?z -> ?z => maybe.map square $2
legacy_capture : ?z -> ?z => maybe.map (@= &square) .
manual : z -> z => opt.map . .
sign : s -> s => str_identity .
str_identity : s -> s => .
result : z^s -> z^s => res.bimap square sign
reduce : stream[z] -> z => stream.fold 10z (- $1 $2)
!^ =>
    ! print (named (?1 5z), @ compact (?1 4z), @ offside ?0, two_inputs () (?1 3z))
    ! print (legacy_capture (?1 2z), manual 7z, result (^1 6z))
    ! print (reduce (stream.from [2z 3z]), arr.ravel (arr.map &square (form [2n] [3z 4z])))
"#,
    );
    fixture.write(
        "opt.flx",
        r#">> (map)
map(a: z, b: z): z := + (+ a b) 20z
"#,
    );
    verifies(
        &fixture,
        "(?1 25, ?1 16, ?0, ?1 9)\n(?1 4, 34, ok 36)\n(5, [9 16])\n",
    );
}

#[test]
fn qualified_roles_preserve_explicit_nary_sources_and_canonical_callback_boundaries() {
    for (decl, diagnostic) in [
        ("bad/2 => maybe.map step", "missing tacit operand 2"),
        ("bad := &2:(maybe.map step)", "missing tacit operand 2"),
        (
            "bad := &2: =>\n    maybe.map $1 $2",
            "not an implicit callback",
        ),
    ] {
        let fixture = Fixture::new(&format!("<< \"opt\" : maybe\nstep => + . 1z\n{decl}\n"));
        let out = canonical(&fixture, "check", "0");
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && error.contains(diagnostic),
            "{error}"
        );
    }
}

#[test]
fn canonical_explicit_forks_share_callback_arity_in_all_three_body_forms() {
    verifies(
        &Fixture::new(
            r#"named/2 : z -> z -> z => @* (- $2 $1) $1 $2
compact : z -> z -> z := &2:(@* (- $2 $1) $1 $2)
offside : z -> z -> z := &2: =>
    @* (- $2 $1) $1 $2
!^ =>
    ! print (named 2z 7z, @@ compact (2z, 7z), @@ offside (2z, 7z))
"#,
        ),
        "(5, 5, 5)\n",
    );
}

#[test]
fn function_expression_declarations_round_trip_through_canonical_formatting() {
    let fixture = Fixture::new(
        r#"f/1:z->z:=@. &g &g
g:z->z=> + . 1z
!^ =>
    ! print f 3z
"#,
    );
    let first = canonical(&fixture, "fmt", "0");
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let formatted = Fixture::new(&String::from_utf8_lossy(&first.stdout));
    let second = canonical(&formatted, "fmt", "0");
    assert!(second.status.success());
    assert_eq!(first.stdout, second.stdout);
    verifies(&formatted, "5\n");
}

#[test]
fn fallible_action_library_operations_have_tacit_callback_roles() {
    verifies(
        &Fixture::new(
            r#"<< "act" : actions
step(n: z): !(z^s) := actions.pure (^1 (+ n 1z))
bind_step : !(z^s) -> !(z^s) => actions.bind_result step
traverse_step : [z] -> !([z]^s) => actions.traverse_result step
!^ =>
    ! print (! bind_step (actions.pure (^1 3z)), ! traverse_step [1z 3z])
"#,
        ),
        "(ok 4, ok [2 4])\n",
    );
}

#[test]
fn implicit_unary_anonymous_roots_keep_nested_construction_eager() {
    for body in [
        "&(&((@= // 1z 0z)))",
        "& =>\n    & =>\n        @= // 1z 0z",
        "&(@>^ 1n &((@= // 1z 0z)))",
        "& =>\n    @>^ 1n &((@= // 1z 0z))",
    ] {
        let fixture = Fixture::new(&format!(
            "p : z -> z := {body}\n!^ =>\n    ! print 42z\n    ! print (@ p 3z)\n"
        ));
        let check = canonical(&fixture, "check", "0");
        assert!(
            check.status.success(),
            "{body}: {}",
            String::from_utf8_lossy(&check.stderr)
        );
        for optimise in ["0", "1"] {
            for mode in ["", "run-hir"] {
                let result = canonical(&fixture, mode, optimise);
                let error = String::from_utf8_lossy(&result.stderr);
                assert!(
                    !result.status.success() && error.contains("division by zero"),
                    "{body}/{mode}: {error}"
                );
                assert!(
                    result.stdout.is_empty(),
                    "{body}/{mode}: expected construction before output, got {:?}",
                    String::from_utf8_lossy(&result.stdout)
                );
            }
        }
    }
}
