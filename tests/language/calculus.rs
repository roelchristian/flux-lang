use super::fixture::{rejects, Fixture};
use crate::support::flux;
use flux_lang::{
    hir::{self, CoreOp, ExprKind, Target},
    semantic,
    types::{Class, Prim, Type},
};
use std::{fmt::Write, process::Output};

fn run_modes(fixture: &Fixture, mut test: impl FnMut(&str, Output)) {
    for optimize in ["0", "1"] {
        for mode in ["", "run-hir"] {
            let mut cmd = flux();
            cmd.current_dir(fixture.path())
                .env("FLUX_OPTIMIZE", optimize);
            if !mode.is_empty() {
                cmd.arg(mode);
            }
            test(
                &format!("{mode} with FLUX_OPTIMIZE={optimize}"),
                cmd.arg("main.flx").output().unwrap(),
            );
        }
    }
}

fn accepts(source: &str, expected: &str) {
    let fixture = Fixture::new(source);
    for mode in ["check", "hir"] {
        let out = fixture.cli(mode, "");
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{mode}: {}\n{source}",
            String::from_utf8_lossy(&out.stderr)
        );
        if mode == "check" {
            assert!(out.stdout.is_empty());
        } else {
            assert!(String::from_utf8_lossy(&out.stdout).contains("HirProgram"));
        }
    }
    run_modes(&fixture, |mode, output| {
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{mode}: {}\n{source}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, expected.as_bytes(), "{mode}");
    });
}

#[test]
fn expected_output_distinguishes_dense_optional_result_and_table_maps() {
    let source = r#"row ::
    value : z
positive : z^s := ^1 12z
negative : z^s := ^0 "calibration"
sample : #row := #[row { value := 2z; } row { value := 3z; }]
source := form [2n 2n] [1z 2z 3z 4z]
dense_map : _ -> array[z] := \xs -> @: &. xs
dense_sum : _ -> array[z] := \xs -> +/ xs
maybe_map : _ -> ?z := \x -> @: &. x
checked_map : _ -> (z^s) := \x -> @: &. x
field(x:row):z := .value x
from_rows : #row -> [z] := @ &@: &field

!^ =>
    ! print (@ dense_map source, @ dense_sum source)
    ! print (@ maybe_map (?1 5z), @ checked_map positive, @ checked_map negative, @ from_rows sample)
"#;
    accepts(
        source,
        concat!(
            "(array [2 2] [1 2 3 4], array [2] [3 7])\n",
            "(?1 5, ok 12, err calibration, [2 3])\n",
        ),
    );

    let parsed = crate::support::parse_historical(source).unwrap();
    let prepared = semantic::prepare(&parsed, semantic::Mode::Script, semantic::Policy::TypedOnly)
        .expect("statically admitted");
    let program = prepared.hir().unwrap();
    hir::validate(program).unwrap();
    let z = Type::Prim(Prim::Z);
    let dense = Type::dense_array(z.clone());
    let option = Type::Optional(Box::new(z.clone()));
    let result = Type::Result(Box::new(z.clone()), Box::new(Type::Prim(Prim::S)));
    for expected in [dense.clone(), option, result] {
        let witness = program
            .arena
            .iter()
            .find(|node| {
                matches!(node.kind, ExprKind::Call(Target::Builtin(CoreOp::Map), _))
                    && node.ty == expected
            })
            .expect("map should have a statically selected result context");
        let ExprKind::Call(_, args) = &witness.kind else {
            unreachable!()
        };
        let callable = Type::Fun(Box::new(z.clone()), Box::new(z.clone()));
        assert_eq!(program.node(args[0]).ty, callable);
        assert_eq!(program.node(args[1]).ty, expected);
    }
    assert!(program.arena.iter().any(|node| {
        matches!(node.kind, ExprKind::Call(Target::Builtin(CoreOp::Sum), _)) && node.ty == dense
    }));
    assert!(program.arena.iter().any(|node| {
        let ExprKind::Reference(Target::Builtin(CoreOp::Map)) = node.kind else {
            return false;
        };
        let Type::Fun(_, tail) = &node.ty else {
            return false;
        };
        matches!(tail.as_ref(),
            Type::Fun(table, seq) if matches!(table.as_ref(), Type::Table(_))
                && seq.as_ref() == &Type::Seq(Box::new(z.clone())))
    }));
}

#[test]
fn unique_numeric_expectations_pass_through_composed_function_operands() {
    accepts(
        r#"neg : _ -> r := \x -> -: x
composed : _ -> r := @. &-: &.
neg_decimal : _ -> d := \x -> -: x
neg_ratio : _ -> q := \x -> -: x

!^ =>
    ! print (@ neg 3r, @ composed 4r, @ neg_decimal 1.25d, @ neg_ratio (/ 1z 3z))
"#,
        "(-3, -4, -1.25, -1/3)\n",
    );

    // Unlike a real result, an integer result fits both natural and integer
    // inputs. Neither a default annotation hole nor composition picks one.
    rejects("neg : _ -> z := \\x -> -: x", &["E0200", "ambiguous"]);
}

#[test]
fn later_uses_settle_each_monomorphic_partial_ref_at_its_own_type() {
    accepts(
        r#"ratio := @ &/ 1.25d
second := @ &/ 5z
offset := @ &+ 2n
mapped := @ &@: &.
reported := @ &@: &.
screened := @ &@: &.
failure : z^s := ^0 "recorded"

!^ =>
    ! print (@ ratio 2z, @ ratio -5z, @ second 2.5d, @ offset 3.25d)
    ! print (@ mapped [3z 4z], @ reported failure, @ screened (?1 "keeper"))
"#,
        "(5/8, -1/4, 2, 5.25)\n([3 4], err recorded, ?1 keeper)\n",
    );
}

#[test]
fn monomorphic_relations_follow_captures_through_local_dependency_groups() {
    accepts(
        r#"demo(x:z):(q, s) :=
    scale := @ &/ 1.25d
    answer(k:n,v:z):q := ? =>
        = k 0n : @ scale v
        _ : answer (- k 1n) v
    map := @ &@: &.
    keep(heading:s):?s := @ map (?1 heading)
    (answer 3n x, ?! keep "kept")

!^ =>
    ! print demo 2z
"#,
        "(5/8, kept)\n",
    );
}

#[test]
fn a_late_constraint_does_not_generalize_an_expansive_partial() {
    for source in [
        "by2 := @ &/ 2d\nfirst := @ by2 3d\nsecond := @ by2 3z\n",
        "mapping := @ &@: &.\nfirst := @ mapping [1z]\nsecond := @ mapping (?1 1z)\n",
        "mix := @ &+ 2q\nvalue := @ mix 1r\n",
    ] {
        rejects(source, &["E0200"]);
    }

    // The inferred mapping callback alone does not imply a container.
    rejects("mapping := @ &@: &.\n", &["E0200", "iterable"]);
    rejects("square(x:~a):~a := * x x\n", &["E0200", "lacks"]);
}

#[test]
fn an_impossible_partial_is_reported_before_a_later_error() {
    for (operand, failure) in [
        ("&+ 1b", "b does not satisfy num"),
        ("&- \"text\"", "s does not satisfy num"),
    ] {
        rejects(
            &format!("poison := @ {operand}\nfurther := .absent 2n\n"),
            &["main.flx:1:13", "E0200", failure],
        );
    }
}

fn gcd(a: i64, b: i64) -> i64 {
    if b == 0 {
        a.abs()
    } else {
        gcd(b, a % b)
    }
}

#[test]
fn decimal_division_keeps_exact_normalized_ratios_in_an_independent_oracle() {
    let mut source = String::new();
    let mut expected = String::new();
    let cases: [(i64, i64); 9] = [
        (100, 6),
        (-125, 12),
        (125, -12),
        (-175, -7),
        (205, 11),
        (-299, -3),
        (600, 12),
        (1000, -25),
        (39, 13),
    ];
    for (i, (hundredths, divisor)) in cases.into_iter().enumerate() {
        let sign = if hundredths < 0 { "-" } else { "" };
        let magnitude = hundredths.abs();
        writeln!(
            &mut source,
            "ratio{i} := @ &/ {sign}{}.{:02}d",
            magnitude / 100,
            magnitude % 100,
        )
        .unwrap();
        writeln!(&mut source, "value{i} := @ ratio{i} {divisor}z").unwrap();

        let numerator = hundredths * divisor.signum();
        let denominator = divisor.abs() * 100;
        let common = gcd(numerator, denominator);
        match denominator / common {
            1 => writeln!(&mut expected, "{}", numerator / common).unwrap(),
            d => writeln!(&mut expected, "{}/{d}", numerator / common).unwrap(),
        }
    }
    source.push_str("!^ =>\n");
    for i in 0..cases.len() {
        writeln!(&mut source, "    ! print value{i}").unwrap();
    }
    accepts(&source, &expected);
}

#[test]
fn delayed_division_does_not_move_its_runtime_failure_before_previous_effects() {
    let source = r#"one := @ &/ 1d
!^ =>
    ! print "before"
    ! print @ one 0z
    ! print "unreachable"
"#;
    let fixture = Fixture::new(source);
    assert!(fixture.cli("check", "").status.success());
    run_modes(&fixture, |mode, out| {
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{mode}: {stderr}");
        assert_eq!(out.stdout, b"before\n", "{mode}: {stderr}");
        assert!(stderr.contains("division by zero"), "{mode}: {stderr}");
    });
}

#[test]
fn tacit_composition_keeps_scalar_schemes_and_legacy_sequence_default() {
    let source = r#"<< "math"
square/1 => * . .
cube/1 => * . square
sumsq/1 => +/ (@: square)
norm/1 => math.sqrt sumsq
dense_sumsq/1 : array[r] -> array[r] => +/ (@: square)
dense_norm/1 => math.sqrt dense_sumsq

!^ =>
    ! print (cube 2n, cube -2z, cube 0.5q, cube 1.2d, cube 2r)
    ! print (norm [3z 4z], norm [3r 4r])
    ! print dense_norm form [1n 2n] [3r 4r]
"#;
    accepts(source, "(8, -8, 1/8, 1.728, 8)\n(5, 5)\narray [1] [5]\n");

    let parsed = crate::support::parse_historical(source).unwrap();
    let prepared = semantic::prepare(&parsed, semantic::Mode::Script, semantic::Policy::TypedOnly)
        .expect("statically admitted");
    let hir = prepared.hir().unwrap();
    let cube = hir
        .groups
        .iter()
        .flatten()
        .find(|definition| definition.span.start == source.find("cube/1").unwrap())
        .expect("source-backed cube definition");
    let [v] = cube.scheme.vars.as_slice() else {
        panic!("cube lost its rank-one numeric scheme: {:?}", cube.scheme)
    };
    assert_eq!(
        cube.scheme.ty,
        Type::Fun(Box::new(Type::Var(*v)), Box::new(Type::Var(*v)))
    );
    assert!(
        cube.scheme
            .constraints
            .iter()
            .any(|c| c.class == Class::Num && c.ty == Type::Var(*v)),
        "{:?}",
        cube.scheme
    );
}

#[test]
fn an_explicit_module_interface_remains_independent_of_its_consumer() {
    let fixture = Fixture::new(
        r#"<< "./library.flx" : library
value := @ library.scale 3z
"#,
    );
    fixture.write(
        "library.flx",
        r#">> (scale)
scale : d -> q := @ &/ 2d
"#,
    );
    let interface = flux()
        .current_dir(fixture.path())
        .args(["interface", "library.flx"])
        .output()
        .unwrap();
    assert!(
        interface.status.success() && interface.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&interface.stderr)
    );
    let stdout = String::from_utf8_lossy(&interface.stdout);
    assert!(
        stdout.contains("scale") && stdout.contains("d->q"),
        "{stdout}"
    );
    let rejection = fixture.cli("check", "");
    let stderr = String::from_utf8_lossy(&rejection.stderr);
    assert!(!rejection.status.success() && rejection.stdout.is_empty());
    assert!(
        stderr.contains("main.flx:2:") && stderr.contains("E0200"),
        "{stderr}"
    );
}
