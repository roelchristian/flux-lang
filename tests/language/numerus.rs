use super::fixture::Fixture;
use crate::support::{configure_execution, flux, script_command, script_output};
use flux_lang::parser::{parse_with_syntax, SyntaxPolicy};

const CANONICAL: &str = "--canonical-syntax";
const HISTORICAL: &str = "--historical-syntax";

fn accepts(source: &str, output: &str) {
    let fixture = Fixture::new(source);
    let check = script_output(fixture.path(), [CANONICAL, "check"], "main.flx");
    assert!(check.status.success(), "{check:?}");
    for mode in [vec![CANONICAL], vec![CANONICAL, "run-hir"]] {
        for generic in [false, true] {
            let mut command = script_command(fixture.path(), mode.iter().copied(), "main.flx");
            configure_execution(&mut command, generic, &[]);
            let run = command.output().unwrap();
            assert!(run.status.success(), "{run:?}");
            assert_eq!(run.stdout, output.as_bytes());
        }
    }
}

#[test]
fn independent_arguments_and_callable_aliases_need_no_header_count() {
    accepts(
        r#"later := after 7z 2z
after => sub
sub => - $2 $1
add => +
first/2 => $1
gap => $2
short/1 : z -> z -> z => +
affine => + (* $1 $2) $3
square => * . .
rotated => @~ -
square_twice => square square
absent => 10z
unit => ()

!^ =>
    ! print (later, add 2z 3z, first "yes" 0z, gap "ignore" 4z)
    ! print (affine 2z 3z 4z, square_twice 3z, rotated 7z 2z)
    ! print (@ (short 3z) 4z, absent 99z, unit 0z)
"#,
        "(-5, 5, yes, 4)\n(10, 81, -5)\n(7, 10, ())\n",
    );
}

#[test]
fn holes_follow_authored_order_across_grouping_and_offside_operands() {
    accepts(
        r#"affine =>
    +
        * _ _
        _
subtract := &(- _ _)
multiline := & =>
    - _ _
third/3 => + _ _
five := &2:(+ _ 1z)

!^ =>
    ! print (affine 2z 3z 4z, @@ subtract (7z,2z), @@ multiline (9z,2z))
    ! print (third 2z 3z 99z, @@ five (4z,99z))
"#,
        "(10, 5, 7)\n(5, 5)\n",
    );
}

#[test]
fn nested_callback_and_capture_scopes_do_not_leak_input_evidence() {
    accepts(
        r#"<< "arr" : a

xs : [z] := [1z 2z 3z 4z]
sum => /: (+ $1 $2) 0z .
axis_sum => a.fold 1n (+ _ _) 0z .
with_hole => /: (+ _ _) _ _
from_capture => + (@= @@ &(- _ _) (5z,2z)) $2
identity => (@= @ . 9z)
positive => > . 0z

!^ =>
    ! print (sum xs, with_hole 10z xs, from_capture "unused" 4z, identity (), positive 2z)
    ! print ,. axis_sum (#* [3n] [2z 3z 4z])
"#,
        "(10, 20, 7, 9, 1b)\n[9]\n",
    );
}

#[test]
fn ungrouped_ordinary_capture_boundaries_do_not_supply_inputs() {
    accepts(
        r#"conversion => + @= :z @ . 4z _
through_forward => + @= forward . 4z _
through_lambda : z -> z => + @= @ (\through_lambda -> through_lambda) 4z _
capture_lambda => @, @= \capture_lambda -> capture_lambda _
captured_choice => @, (@, @= ? 1b @ . 2z 3z _) _
captured_fork => @, (@, @= & @* + . . _) _
through_match =>
    +
        @= ?= 4z =>
            _ : 2z
        (+ _ _)
forward : (z->z) -> z -> z => $2

!^ =>
    ! print (conversion 3z, through_forward 3z, through_lambda 3z)
    pair := capture_lambda 3z
    ! print (@ (.1 pair) 4z, .2 pair, through_match 3z 4z)
    nested := captured_fork 3z 4z
    ! print (captured_choice 3z 4z, @ (.1 (.1 nested)) 5z, .2 (.1 nested), .2 nested)
"#,
        "(7, 7, 7)\n(4, 3, 9)\n(((2, 3), 4), 10, 3, 4)\n",
    );
}

#[test]
fn lexical_shadowing_and_module_interface_preserve_syntactic_counts() {
    let fixture = Fixture::new(
        r#"<< "./ops.flx" : ops
external => ops.sum
sum => +

local(u:()):z :=
    value := \x -> + x 5z
    sum := value
    later => alias
    alias => sum
    later 3z

!^ =>
    ! print (ops.sum 9z 2z, external 2z 7z, local ())
"#,
    );
    fixture.write(
        "ops.flx",
        r#">> (sum)
sum : z -> z -> z => plus
plus => + _ _
"#,
    );
    let run = script_output(fixture.path(), [CANONICAL, "run-hir"], "main.flx");
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"(11, 9, 8)\n");
    let interface = flux()
        .current_dir(fixture.path())
        .args([CANONICAL, "interface", "ops.flx"])
        .output()
        .unwrap();
    assert!(interface.status.success(), "{interface:?}");
    assert!(String::from_utf8_lossy(&interface.stdout).contains("callable/2 sum"));
}

#[test]
fn named_compact_and_layout_bodies_share_authored_hole_order() {
    accepts(
        r#"named => + (* _ _) _
compact := &(+ (* _ _) _)
layout := & =>
    +
        (* _ _)
        _
layout_pair := & =>
    @, =>
        + _ _
        _
legacy_hanging := & =>
    @,
        . .
padded/3 => _
residual/1 : z -> z -> z => -
pad := &3:(_)

!^ =>
    ! print (named 2z 3z 4z, @@ compact (2z,3z,4z), @@ layout (2z,3z,4z))
    ! print (@@ layout_pair (2z,3z,4z), @ legacy_hanging 1z)
    ! print (padded 7z () "unused", @@ pad (7z,(),"unused"), @ (residual 9z) 2z)
"#,
        "(10, 10, 10)\n((5, 4), (1, 1))\n(7, 7, 7)\n",
    );
}

#[test]
fn nested_binders_and_captured_ordinary_names_do_not_change_the_parent_arity() {
    accepts(
        r#"name_and_sum =>
    @, =>
        /: (+ _ _) 0z $1
        $2
plus_each => @: &(+ _ _) .
captured(u:()):(z,z) :=
    value := 40z
    choose => @, (@= @ . value) _
    choose 2z

!^ =>
    pending := plus_each [2z 3z]
    ! print (name_and_sum [1z 2z 3z] "kept", @ (?! .: 1n pending) 9z, captured ())
"#,
        "((6, kept), 11, (40, 2))\n",
    );
}

#[test]
fn identically_named_source_members_do_not_supply_native_callback_roles() {
    let fixture = Fixture::new(
        r#"<< "./ops.flx" : arr
reused => arr.fold 10z _ _

!^ =>
    ! print reused 2z 3z
"#,
    );
    fixture.write(
        "ops.flx",
        r#">> (fold)
fold : z -> z -> z -> z => + _ (+ _ _)
"#,
    );
    let out = script_output(fixture.path(), [CANONICAL, "run-hir"], "main.flx");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"15\n");
}

#[test]
fn fixed_unary_modifiers_do_not_occlude_mixed_binding_evidence() {
    for body in [
        "f =>\n    @, =>\n        .\n        @** 2n inc\n        _\n        _\n",
        "f := & =>\n    @, =>\n        .\n        @** 2n inc\n        _\n        _\n",
        "f =>\n    @, =>\n        _\n        @** 2n inc\n        .\n",
    ] {
        let source = format!("inc => + . 1z\n{body}");
        let error = parse_with_syntax(&source, SyntaxPolicy::Canonical).unwrap_err();
        assert!(
            error.to_string().contains("cannot be mixed"),
            "{body}: {error:?}"
        );
    }
}

#[test]
fn deterministic_conflicts_and_scoped_hole_diagnostics() {
    for (source, message) in [
        ("loop => loop\n", "cyclic tacit arity inference"),
        ("a => b\nb => c\nc => a\n", "cyclic tacit arity inference"),
        ("f => + . $2\n", "conflicting tacit arity evidence"),
        ("f => + . _\n", "cannot be mixed"),
        ("f/2 => + _ $2\n", "cannot be mixed"),
        ("f/2 => + _ .\n", "cannot be mixed"),
        ("f := &2:(+ _ .)\n", "cannot be mixed"),
        ("f => /: (+ _ .) 0z .\n", "cannot be mixed"),
        ("f => @: &(+ _ $1) .\n", "cannot be mixed"),
        ("f/2 => .\n", "needs a unary tacit input"),
        ("f/1 => + _ _\n", "outside arity 1"),
        ("f => $65\n", "from 1 to 64"),
        ("f => _ _\n", "unexpected additional tacit operand"),
        (
            "f => @= $2\n",
            "computed capture cannot access tacit arguments",
        ),
    ] {
        let error = parse_with_syntax(source, SyntaxPolicy::Canonical).unwrap_err();
        assert!(error.to_string().contains(message), "{source}: {error:?}");
    }
    assert!(parse_with_syntax("f/2 => g\ng => f\n", SyntaxPolicy::Canonical).is_ok());
}

#[test]
fn historical_residual_arity_can_be_pinned_in_canonical_source() {
    let body = "\n!^ =>\n    ! print (@ (partial 3z) 4z)\n";
    let historical = Fixture::new(&format!("partial : z->z->z => +{body}"));
    let run = script_output(historical.path(), [HISTORICAL, "run-hir"], "main.flx");
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"7\n");
    let incompatible = script_output(historical.path(), [CANONICAL, "check"], "main.flx");
    assert!(!incompatible.status.success(), "{incompatible:?}");
    accepts(&format!("partial/1 : z->z->z => +{body}"), "7\n");
}

#[test]
fn migration_pins_pre_numerus_binary_aliases_without_writing_files() {
    let source = r#"partial : z -> z -> z => (+)
again => partial
padded/3 : z -> s -> n -> z => $1
anonymous := &2:($1)
explicit/1 : z -> z -> z => -
local(x:z):z :=
    inside : z -> z -> z => +
    @ (inside x) 5z

!^ =>
    ! print (@ (again 3z) 4z, local 3z)
    ! print (padded 6z "unused" 1n, @@ anonymous (6z,"unused"), @ (explicit 9z) 3z)
"#;
    let fixture = Fixture::new(source);
    let output = script_output(fixture.path(), ["migrate", "--to", "0.46"], "main.flx");
    assert!(output.status.success(), "{output:?}");
    let rewritten = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        rewritten,
        source
            .replace("partial :", "partial/1 :")
            .replace("inside :", "inside/1 :"),
    );
    assert_eq!(
        std::fs::read_to_string(fixture.path().join("main.flx")).unwrap(),
        source
    );
    accepts(&rewritten, "(7, 8)\n(6, 6, 6)\n");
}

#[test]
fn large_lexical_alias_graph_is_stack_safe_before_type_inference() {
    let mut source = String::new();
    for i in 0..3000 {
        source.push_str(&format!("f{i} => f{}\n", i + 1));
    }
    source.push_str("f3000 => +\n");
    let first = parse_with_syntax(&source, SyntaxPolicy::Canonical).unwrap();
    assert!(
        matches!(&first.defs[0], flux_lang::parser::Stmt::Def { params, .. } if params.len() == 2)
    );
}
