//! Conformance of the sequence-only prefix, suffix and block maps.
use super::fixture::Fixture;
use crate::support::{configure_execution, script_command, script_output};
use flux_lang::{lexer, parser, parser::SyntaxPolicy};
use std::{fmt::Write, process::Output};

const CANONICAL: &str = "--canonical-syntax";

fn all_modes(fixture: &Fixture, limits: &[(&str, &str)], mut check: impl FnMut(Output)) {
    for flags in [vec![CANONICAL], vec![CANONICAL, "run-hir"]] {
        for generic in [false, true] {
            let mut command = script_command(fixture.path(), flags.iter().copied(), "main.flx");
            configure_execution(&mut command, generic, limits);
            check(command.output().unwrap());
        }
    }
}

fn accepts(source: &str, limits: &[(&str, &str)], expected: &str) {
    let fixture = Fixture::new(source);
    let checked = script_output(fixture.path(), [CANONICAL, "check"], "main.flx");
    assert!(checked.status.success(), "{checked:?}");
    all_modes(&fixture, limits, |out| {
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, expected.as_bytes());
    });
}

fn faults(source: &str, limits: &[(&str, &str)], diagnostic: &str) {
    let fixture = Fixture::new(source);
    let checked = script_output(fixture.path(), [CANONICAL, "check"], "main.flx");
    assert!(checked.status.success(), "{checked:?}");
    all_modes(&fixture, limits, |out| {
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{stderr}");
        assert_eq!(out.stdout, b"before\n", "{stderr}");
        assert!(
            stderr.contains("R0001") && stderr.contains(diagnostic),
            "expected {diagnostic:?}: {stderr}"
        );
    });
}

#[test]
fn sequence_neighborhoods_preserve_order_and_blocks_keep_the_short_tail() {
    accepts(
        r#"sample : [z] := [1z 2z 4z 8z 16z]
!^ =>
    ! print (@[ . sample, @] . sample)
    ! print (@][ 2n . sample, @][ 5n . sample, @][ 1n . sample)
    ! print (@][ 1000000000000000000000000000000000000000000000n . sample, @[] 2n . sample)
"#,
        &[],
        "([[1] [1 2] [1 2 4] [1 2 4 8] [1 2 4 8 16]], [[1 2 4 8 16] [2 4 8 16] [4 8 16] [8 16] [16]])\n([[1 2] [4 8] [16]], [[1 2 4 8 16]], [[1] [2] [4] [8] [16]])\n([[1 2 4 8 16]], [[1 2] [2 4] [4 8] [8 16]])\n",
    );
}

#[test]
fn native_count_and_integer_sum_keep_the_staged_sequence_contracts() {
    accepts(
        r#"xs : [z] := [4z 6z 8z 10z 12z]
wide : [z] := [170141183460469231731687303715884105727z 1z -170141183460469231731687303715884105727z]
rounding : [r] := [1e16r 1r -1e16r]
!^ =>
    ! print (@[ &# xs, @] &# xs, @][ 2n &# xs, @[] 2n &# xs)
    ! print (== (@[ &+/ wide) [170141183460469231731687303715884105727z 170141183460469231731687303715884105728z 1z])
    ! print (== (@[ &+/ rounding) [1e16r 1e16r 0r], == (@] &+/ rounding) [0r -1e16r -1e16r])
"#,
        &[],
        "([1 2 3 4 5], [5 4 3 2 1], [2 2 1], [2 2 2 2])\n1b\n(1b, 1b)\n",
    );

    faults(
        r#"xs : [z] := [0z 0z]
!^ =>
    ! print "before"
    ! print @[ &# xs
"#,
        &[("FLUX_MAX_EXACT_BITS", "1")],
        "exact numeric resource bit limit exceeded",
    );

    faults(
        r#"xs : [z] := [170141183460469231731687303715884105727z 170141183460469231731687303715884105727z 170141183460469231731687303715884105727z]
!^ =>
    ! print "before"
    ! print @[ &+/ xs
"#,
        &[("FLUX_MAX_EXACT_BITS", "128")],
        "exact numeric resource bit limit exceeded",
    );
}

#[test]
fn first_class_and_partially_applied_neighborhood_operators_keep_their_checked_types() {
    accepts(
        r#"total(items:[z]):z := +/ items
prefix : ([z] -> z) -> [z] -> [z] := &@[
suffix : ([z] -> z) -> [z] -> [z] := &@]
block : n -> ([z] -> z) -> [z] -> [z] := &@][
each_prefix := @ prefix &total
each_pair := @ (@ block 2n) &total
sample : [z] := [1z 2z 4z 8z 16z]
!^ =>
    ! print (@ each_prefix sample, @@ suffix (&total, sample), @ each_pair sample)
    ! print (@ each_prefix [7z 9z], @ each_pair [7z 9z 11z])
"#,
        &[],
        "([1 3 7 15 31], [31 30 28 24 16], [3 12 16])\n([7 16], [16 11])\n",
    );
}

#[test]
fn tacit_neighborhoods_supply_implicit_input_and_isolate_callback_holes() {
    accepts(
        r#"total(items:[z]):z := +/ items
prefixes => @[ total
suffixes => @] (+/ _)
pairs => @][ 2n total
with_width => @][ _ (+/ _) _
second => @[ (+/ _) $2
anonymous := &(@] (+/ _))
sample : [z] := [1z 2z 4z 8z 16z]
!^ =>
    ! print (prefixes sample, suffixes sample, pairs sample)
    ! print (with_width 3n sample, second "ignored" sample, @ anonymous sample)
"#,
        &[],
        "([1 3 7 15 31], [31 30 28 24 16], [3 12 16])\n([7 24], [1 3 7 15 31], [31 30 28 24 16])\n",
    );
}

#[test]
fn empty_input_skips_all_callbacks_but_a_zero_block_width_is_invalid() {
    let header = r#"empty : [z] := []
explode(items:[z]):z := // 1z 0z
"#;
    accepts(
        &format!(
            "{header}!^ =>\n    ! print (@[ &explode empty, @] &explode empty, @][ 2n &explode empty)\n"
        ),
        &[],
        "([], [], [])\n",
    );
    faults(
        &format!("{header}!^ =>\n    ! print \"before\"\n    ! print @][ 0n &explode empty\n"),
        &[],
        "block width must be positive",
    );
}

#[test]
fn a_short_tail_uses_only_its_actual_slots_and_triangular_admission_precedes_callbacks() {
    let header = r#"sample := .. 1z 7z
explode(items:[z]):z := // 1z 0z
!^ =>
    ! print "before"
"#;
    accepts(
        &format!("{header}    ! print @][ 3n &+/ sample\n"),
        &[("FLUX_MAX_ELEMENTS", "7")],
        "before\n[6 15 7]\n",
    );
    for (head, name) in [("@[", "prefix"), ("@]", "suffix")] {
        faults(
            &format!("{header}    ! print {head} &explode sample\n"),
            &[("FLUX_MAX_ELEMENTS", "27")],
            &format!("{name} windows output exceeds the collection limit"),
        );
        faults(
            &format!("{header}    ! print {head} &explode sample\n"),
            &[("FLUX_MAX_ELEMENTS", "28")],
            "division by zero",
        );
    }
}

#[test]
fn staged_slot_work_is_charged_before_any_neighborhood_callback() {
    let header = r#"sample := .. 1z 64z
explode(items:[z]):z := // 1z 0z
!^ =>
    ! print "before"
"#;
    for head in ["@[", "@]"] {
        faults(
            &format!("{header}    ! print {head} &explode sample\n"),
            &[("FLUX_MAX_WORK", "512")],
            "limit exhausted",
        );
        faults(
            &format!("{header}    ! print {head} &explode sample\n"),
            &[("FLUX_MAX_WORK", "3000")],
            "division by zero",
        );
    }
    faults(
        &format!("{header}    ! print @][ 64n &explode sample\n"),
        &[("FLUX_MAX_WORK", "110")],
        "limit exhausted",
    );
    faults(
        &format!("{header}    ! print @[] 64n &explode sample\n"),
        &[("FLUX_MAX_WORK", "110")],
        "division by zero",
    );
}

#[test]
fn preflight_admits_all_slices_before_calling_any_callback() {
    let header = r#"sample := .. 1z 32z
explode(items:[z]):z := // 1z 0z
!^ =>
    ! print "before"
"#;
    for head in ["@[", "@]"] {
        faults(
            &format!("{header}    ! print {head} &explode sample\n"),
            &[("FLUX_MAX_MEMORY", "9000")],
            "tracked runtime memory limit",
        );
    }
}

#[test]
fn the_first_callback_failure_is_the_first_neighborhood_in_logical_order() {
    let header = r#"sample : [z] := [1z 3z 7z]
prefix(items:[z]):z := ? (= (# items) 1n) (// 1z 0z) (?! ?0)
suffix(items:[z]):z := ? (= (# items) 3n) (// 1z 0z) (?! ?0)
block(items:[z]):z := ? (= (?! .: 1n items) 1z) (// 1z 0z) (?! ?0)
!^ =>
    ! print "before"
"#;
    for call in [
        "@[ &prefix sample",
        "@] &suffix sample",
        "@][ 2n &block sample",
    ] {
        faults(
            &format!("{header}    ! print {call}\n"),
            &[],
            "division by zero",
        );
    }
}

#[test]
fn optional_fallible_callable_and_suspended_results_are_not_unwrapped_or_forced() {
    accepts(
        r#"issue ::
    | broken
maybe(items:[z]):?z := ? (= (# items) 2n) ?0 (?1 (+/ items))
outcome(items:[z]):z^issue := ? (= (# items) 2n) (^0 broken) (^1 (+/ items))
plus(items:[z]):z -> z :=
    total := +/ items
    \extra -> + total extra
report(items:[z]):!(()^ioerr) := print +/ items
sample : [z] := [1z 2z 4z]
saved := @] &plus sample
pending := @][ 2n &report sample
!^ =>
    ! print (@[ &maybe sample, @] &outcome sample)
    ! print (@ (?! .: 1n saved) 10z, @ (?! .: 3n saved) 10z)
    ! print "constructed"
    ! print # pending
    ! (?! .: 2n pending)
    ! print "end"
"#,
        &[],
        "([?1 1 ?0 ?1 7], [ok 7 err broken ok 4])\n(17, 14)\nconstructed\n2\n4\nend\n",
    );
}

#[test]
fn neighborhood_maps_only_accept_sequences_and_unary_typed_callbacks() {
    let header = r#"number(x:z):z := x
total(items:[z]):z := +/ items
grid := #* [3n] [1z 2z 3z]
sample : [z] := [1z 2z 3z]
"#;
    for call in [
        "@[ &number sample",
        "@] &number sample",
        "@][ 2n &number sample",
        "@[ &total grid",
        "@] &total grid",
        "@][ 2n &total grid",
        "@][ 2z &total sample",
    ] {
        let fixture = Fixture::new(&format!("{header}wrong := {call}\n"));
        let checked = script_output(fixture.path(), [CANONICAL, "check"], "main.flx");
        let stderr = String::from_utf8_lossy(&checked.stderr);
        assert!(
            !checked.status.success() && checked.stdout.is_empty() && stderr.contains("E0200"),
            "{call}: {stderr}"
        );
    }
}

#[test]
fn canonical_lexing_preserves_compact_application_and_uses_longest_match() {
    let modern = lexer::lex_canonical("@[] @[ @] @][").unwrap();
    assert_eq!(
        modern
            .iter()
            .map(|token| token.text.as_str())
            .collect::<Vec<_>>(),
        ["@[]", "@[", "@]", "@]["]
    );
    let historical = lexer::lex("@[] @[ @] @][").unwrap();
    assert_eq!(
        historical
            .iter()
            .map(|token| token.text.as_str())
            .collect::<Vec<_>>(),
        ["@", "[", "]", "@", "[", "@", "]", "@", "]", "["]
    );
    for syntax in [SyntaxPolicy::Canonical, SyntaxPolicy::Historical] {
        let compact = parser::parse_with_syntax("x := @[1z] 2z\n", syntax).unwrap();
        let parser::Stmt::Def {
            body: parser::Expr::Call(head, args),
            ..
        } = &compact.defs[0]
        else {
            panic!("application and list should remain separate in {syntax:?}");
        };
        assert_eq!(head, "@");
        assert!(matches!(&args[0], parser::Expr::Array(items) if items.len() == 1));
    }
    accepts(
        r#"cut : () -> ([z] -> [z]) => @[: 1n
!^ =>
    ! print (@ (cut ()) [9z 8z])
"#,
        &[],
        "[9]\n",
    );
}

#[test]
fn neighborhood_outputs_match_an_independent_materialized_oracle() {
    let mut source = String::from("empty : [z] := []\n!^ =>\n");
    let mut expected = String::new();
    let sequences: &[&[i32]] = &[&[], &[0], &[4, -2], &[-3, 7, -5, 1], &[2, 1, 0, 1, 2]];
    let render = |sums: Vec<i32>| {
        let cells = sums.iter().map(i32::to_string).collect::<Vec<_>>();
        format!("[{}]", cells.join(" "))
    };
    for input in sequences {
        let n = input.len();
        let operand = if n == 0 {
            String::from("empty")
        } else {
            let items = input
                .iter()
                .map(|item| format!("{item}z"))
                .collect::<Vec<_>>()
                .join(" ");
            format!("[{items}]")
        };
        for (op, oracle) in [
            ("@[", (1..=n).map(|end| input[..end].iter().sum()).collect()),
            (
                "@]",
                (0..n).map(|start| input[start..].iter().sum()).collect(),
            ),
        ] {
            writeln!(source, "    ! print {op} &+/ {operand}").unwrap();
            writeln!(expected, "{}", render(oracle)).unwrap();
        }
        for width in 1..=n + 2 {
            let oracle = input
                .chunks(width)
                .map(|chunk| chunk.iter().sum())
                .collect();
            writeln!(source, "    ! print @][ {width}n &+/ {operand}").unwrap();
            writeln!(expected, "{}", render(oracle)).unwrap();
        }
    }
    accepts(&source, &[], &expected);
}
