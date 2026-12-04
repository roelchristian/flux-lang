use super::fixture::{accepts_with_policies, Fixture};
use crate::support::{
    assert_script as accept, flux, piped_output, reject_script as reject, script_output, TempDir,
};
use std::{path::Path, process::Output};

fn cli(dir: &TempDir, from: &str, command: &str, root: impl AsRef<Path>) -> Output {
    script_output(
        &dir.join(from),
        Some(command).filter(|mode| !mode.is_empty()),
        root,
    )
}

#[test]
fn checked_tacit_fixtures_have_their_expected_semantics() {
    Fixture::new(include_str!("../fixtures/canonica/tacit.flx"))
        .accepts("", "(10, 13, 12, identity)\n");
    Fixture::new(include_str!("../fixtures/canonica/tacit-finance.flx"))
        .accepts("", "([C], [0.00 0.00 0.02])\n");
}

#[test]
fn local_module_exports_can_carry_typed_tacit_values() {
    let f = TempDir::new("flux-tacit");
    f.write(
        "app/lib.flx",
        r#">> (id, add_cents)
id(x:~a):~a := @ &. x
levy(x:d):d := + x 0.005d
tenfold(x:d):d := * x 10d
add_cents:d->d := (& =>
    @. levy tenfold
)"#,
    );
    f.write(
        "app/main.flx",
        r#"<< "lib.flx" : ext
!^ =>
    ! print (ext.id "salve", ext.id 12z, @ ext.add_cents 9.995d)
"#,
    );
    accept(&f, "", "app/main.flx", "(salve, 12, 99.955)\n");
}

#[test]
fn generic_identity_open_rows_and_checked_numeric_lifting() {
    Fixture::new(
        r#"
sale :: { revenue:d, cost:d, tax:d }
gain := (& =>
    @* - .revenue (@* + .cost .tax)
)
gain_sale:sale->d := (& =>
    @* - .revenue (@* + .cost .tax)
)
identity := (& =>
    .
)
square_sum:[d]->d := (& =>
    @. +/ (@* * . .)
)
! =>
    (^= ! print (@ identity 4z,
                @ identity "salve",
                @ gain_sale sale { revenue := 9.00d, cost := 1.20d, tax := 0.500d },
                @ gain .{ revenue := 9z, cost := 1z, tax := 2z, extra := "open row" },
                @ square_sum [1.20d 2.0d]) =>
        _ : ()
    )
"#,
    )
    .accepts("", "(4, salve, 7.300, 6, 5.4400)\n");
}

#[test]
fn strict_prefix_grammar_does_not_admit_application_or_trains_in_tacit_form() {
    let f = TempDir::new("flux-tacit");
    for source in [
        "value := &(. .)",
        "value := &(@. .)",
        "value := &(@* + .)",
        "value := &(@? +)",
        "value := &(!)",
        "value := &($)",
    ] {
        f.write("script.flx", format!("{source}\n! =>\n    ()\n"));
        reject(&f, "script.flx", &["script.flx:"]);
    }
}

#[test]
fn compact_ordinary_application_keeps_existing_selectors_and_guards() {
    Fixture::new(
        r#"
inc(x:z):z := + x 1
dec(x:z):z := - x 1
box := .{ fn := &inc }
a := @ (.fn box) 4z
b := @(? =>
    1b : &inc
    _ : &dec
) 4z
c := @ (?! (?1 &inc)) 4z
! =>
    (^= ! print (a,b,c) =>
        _ : ()
    )
"#,
    )
    .accepts("", "(5, 5, 5)\n");
}

#[test]
fn malformed_tacit_nodes_have_targeted_diagnostics() {
    let f = TempDir::new("flux-tacit");
    for (expression, expected) in [
        ("(& =>\n    @. +/\n)", "expected tacit operand"),
        ("(& =>\n    @* + .\n)", "expected tacit operand"),
        ("(& =>\n    @? +\n)", "legacy tacit hook"),
        (
            "(& =>\n    +/ #\n)",
            "cardinality on an unknown collection shape",
        ),
        (
            "(& =>\n    !\n)",
            "effect execution and error handling are not tacit operations",
        ),
        ("(& =>\n    $\n)", "is a pipeline placeholder"),
    ] {
        f.write(
            "script.flx",
            format!("value := {expression}\n! =>\n    ()\n"),
        );
        reject(&f, "script.flx", &[expected]);
    }
}

#[test]
fn fork_fails_at_the_left_branch_before_evaluating_the_right() {
    let f = TempDir::new("flux-tacit");
    f.write(
        "script.flx",
        r#"left(x:z):q := / x 0z
right(x:z):q := / x 0z
fork := (& =>
    @* + left right
)
! =>
    (^= ! print @ fork 1z =>
        _ : ()
    )
"#,
    );
    let checked = cli(&f, "", "check", "script.flx");
    assert!(checked.status.success(), "{checked:?}");
    for command in ["", "run-hir"] {
        let out = cli(&f, "", command, "script.flx");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            stderr.contains("script.flx:1:") && !stderr.contains("script.flx:2:"),
            "{command}: {stderr}"
        );
    }
}

#[test]
fn a_tacit_action_constructor_remains_suspended_and_result_provenance_survives() {
    let f = TempDir::new("flux-tacit");
    f.write(
        "script.flx",
        r#"<< "math"
twice(x:d):d := * x 2d
zero(x:d):d := 0.00d
checked_div := (& =>
    @* math.div twice zero
)
make_action:d->!(()^ioerr) := (& =>
    @. print twice
)
pending := @ make_action 7.0d
! =>
    (^= ! @ make_action 2.0d =>
        _ : ()
    )
    (^ =>
        result := @ checked_div 9.00d
        ^? result
        ()
    )
"#,
    );
    for command in ["check", "hir"] {
        let out = cli(&f, "", command, "script.flx");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{command}: {stderr}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("14.0\n"));
    }
    for command in ["", "run-hir"] {
        let out = cli(&f, "", command, "script.flx");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{command}: {stderr}");
        assert_eq!(out.stdout, b"4.0\n", "{command}: {stderr}");
        assert!(
            stderr.contains("script.flx:5:")
                && stderr.contains("divzero")
                && stderr.contains("propagated here"),
            "{command}: {stderr}"
        );
    }
}

#[test]
fn exact_tacit_and_explicit_forms_agree_on_a_deterministic_sample() {
    let mut state = 0x1234_5678_u32;
    let mut numbers = vec!["-9999999999999999999999999999999999999999999999.00d".to_owned()];
    for i in 0..64 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let amount = state % 100_000;
        let sign = if i % 3 == 0 { "-" } else { "" };
        numbers.push(format!("{sign}{}.{:02}d", amount / 100, amount % 100));
    }
    let input = numbers.join(" ");
    let template = r#"<< "math"
sq(x:d):d := * x x
double(x:d):d := + x x
round(x:d):d := math.quantize 2n x
op:d->d := IMPLEMENTATION
!^ =>
    ! print (@: op [INPUT])
"#;
    let source = |expression: &str| {
        template
            .replace("INPUT", &input)
            .replace("IMPLEMENTATION", expression)
    };
    let reference = flux_lang::run_source(&source(r"\x -> round (- (sq x) (double x))")).unwrap();
    assert!(reference.stdout.contains(".00"));
    accepts_with_policies(
        &source("(& =>\n    @. round (@* - sq double)\n)"),
        &reference.stdout,
    );
}

#[test]
fn repl_and_formatter_handle_multiline_tacit_delimiters() {
    let f = TempDir::new("flux-tacit");
    let source = "sq:z->z := (& =>\n    -- Keep this comment and both signs.\n    @* * . .\n)\n";
    f.write("multiline.flx", source);
    let formatted = cli(&f, "", "fmt", "multiline.flx");
    assert!(formatted.status.success(), "{formatted:?}");
    let formatted = String::from_utf8(formatted.stdout).unwrap();
    let token_text = |s: &str| {
        flux_lang::lexer::lex(s)
            .unwrap()
            .into_iter()
            .map(|t| t.text)
            .collect::<Vec<_>>()
    };
    assert_eq!(token_text(source), token_text(&formatted));
    assert!(formatted.contains("-- Keep this comment and both signs."));
    let input = format!(
        "{source}:type @ sq 6\n@ sq 6\n:schema @ ((& =>\n    .\n)) (#: .{{ x := [1 2] }})\n:quit\n"
    );
    let out = piped_output(flux().current_dir(f.path()), input.as_bytes());
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("36 : z") && text.lines().any(|line| line == "z"),
        "{text}"
    );
    assert!(text.contains(".{ x:z }"), "{text}");
}

#[test]
fn implicit_heads_and_bare_branches_have_fixed_delimited_arities() {
    accepts_with_policies(
        r#"<< "str"
<< "math"
sq/1 : ~a->~a | num ~a => * . .
cube/1 => * . sq
fourth/1 => sq sq
affine/3 => + (* $1 $2) $3
sqdiff/2 => sq (- $1 $2)
norm/2 : q->q->r =>
    math.sqrt
        +
            sq $1
            sq $2
clean/1 => str.lower str.trim
left/1 => + (sq sq) .
right/1 => + sq (sq .)

!^ =>
    ! print (sq 3z, cube 3z, fourth 3z, affine 2z 3z 4z, sqdiff 10z 3z)
    ! print (norm 3q 4q, clean "  Mixed Case  ", left 2z, right 2z)
"#,
        "(9, 27, 81, 10, 49)\n(5, mixed case, 18, 8)\n",
    );
}

#[test]
fn constants_identity_open_rows_and_captures_share_ordinary_types() {
    accepts_with_policies(
        r#"identity := .
square/1 => * . .
delta/1 => - .measured .reference
literals/1 =>
    @, =>
        12q
        "north"
        'x'
        1b
        ()
shift(base:z):z :=
    step/1 => + . (@= base)
    step 5z

!^ =>
    ! print (@ identity "same", @ identity 9z, @ &. 2q)
    ! print (square 1.20d, delta .{ measured := 7z, reference := 2z },
        delta .{ station := "nw", reference := 2.75d, measured := 5.00d })
    ! print (literals "unused", shift 4z)
"#,
        "(same, 9, 2)\n(1.4400, 5, 2.25)\n((12, north, x, 1b, ()), 9)\n",
    );
}

#[test]
fn pairing_composition_product_and_explicit_unknown_arity_fork_agree() {
    accepts_with_policies(
        r#"project/1:.{ endpoints:(.{ x:z }, .{ x:z }) }->z =>
    @. =>
        .x
        .1
        .endpoints
pair/2 =>
    @, =>
        $2
        -- Keep this branch at the same margin.
        $1

        1b
negate(x:z):z := -: x
product/1 => @& negate .
dynamic := \x -> \y -> - x y
difference/2 =>
    @ =>
        dynamic
        $1
        $2
arg := .{ endpoints := (.{ x := 7z }, .{ x := 8z }) }

!^ =>
    ! print (project arg, pair 4z "word", product (3z,"as is"), difference 9z 2z)
"#,
        "(7, (word, 4, 1b), (-3, as is), 7)\n",
    );
}

#[test]
fn collection_callbacks_are_functions_and_contextual_collection_is_explicit_for_many_inputs() {
    accepts_with_policies(
        r#"sq/1 => * . .
squares/1 => @: sq
selected/2 => @: sq $2
positive(x:z):b := > x 2z
filtered/1 => ?: positive
product/1 => @/ *
sum/1 => /: + 0
running/1 => \: + 0
seeded/2 => /: + $1 $2
delta/2 => -
xs:[z] := [1z 2z 3z 4z]
empty:[z] := []

!^ =>
    ! print (squares xs, selected "unused" xs, product xs, product empty)
    ! print (sum xs, running xs, seeded 10z xs, delta 10z 7z, filtered xs)
"#,
        "([1 4 9 16], [1 4 9 16], ?1 24, ?0)\n(10, [0 1 3 6 10], 20, 3, [3 4])\n",
    );
}

#[test]
fn hoisted_local_calls_recursive_calls_and_curried_references_use_one_checked_path() {
    accepts_with_policies(
        r#"walk/2 : n->z->z => ? (= $1 0n) $2 (walk (- $1 1n) (+ $2 1z))

exercise(offset:z):(z,s,z) :=
    first/1 => later .
    later/1 => .
    shift/1 => + . (@= offset)
    (first 3z, first "fresh", shift 4z)

subtract/2 : z->z->z => -
less := @ &subtract 9z
residual/1 : z->z->z := &2:(+ $1 $2)
inline(x:z):z :=
    inc/1 => + . 1z
    inc x
explicit(x:z):z := (=>
    inc/1 => + . 2z
    inc x
)

!^ =>
    ! print (exercise 2z, walk 3n 7z, @ less 5z, @@ &subtract (10z,3z),
        @ (residual 3z) 4z, inline 5z, explicit 5z)
"#,
        "((3, fresh, 6), 10, 4, 7, 7, 6, 7)\n",
    );
}

#[test]
fn imported_arity_and_constructor_identity_are_checked_before_consumer_parsing() {
    let fixture = Fixture::new(
        r#"<< "./ops.flx" : ops
fourth/1:z->z => ops.square ops.square
wrap/1:~a->ops.boxed[~a] => ops.item .
unbox(x:ops.boxed[z]):z := ?= x =>
    ops.item n : n
!^ =>
    ! print (ops.pick 7z "unused",@@ &ops.pick ("kept",1b),fourth 2z,unbox wrap 9z)
"#,
    );
    fixture.write(
        "ops.flx",
        r#">> (pick, square, boxed)
pick/2:~a->~b->~a => $1
square/1:z->z => * . .
boxed[~a] ::
    | item ~a
"#,
    );
    fixture.accepts("", "(7, kept, 16, 9)\n");
    let interface = flux()
        .current_dir(fixture.path())
        .args(["interface", "ops.flx"])
        .output()
        .unwrap();
    assert!(interface.status.success() && interface.stderr.is_empty());
    let text = String::from_utf8(interface.stdout).unwrap();
    for fragment in ["callable/2 pick", "callable/1 square", "boxed"] {
        assert!(text.contains(fragment), "{text}");
    }
}

#[test]
fn conditional_is_lazy_while_partial_calls_do_not_construct_capture_bodies() {
    accepts_with_policies(
        r#"crash(x:z):z := // x 0z
choose/1 : z->z => ? (> . 0z) . crash
expensive/2:z->z->z => + $1 (@= // 1z 0z)
partial := @ &expensive 1z
defer/1:z->!(()^ioerr) => print .
pending := defer 7z

!^ =>
    ! print choose 73z
    ! print "not run yet"
    ! pending
"#,
        "73\nnot run yet\n7\n",
    );
}

#[test]
fn branch_and_argument_failures_precede_combiner_and_capture_failures() {
    for (source, primary, cause) in [
        (
            r#"first(x:z):z := // x 0z
later(x:z):z := ?! (?0)
combine(x,y:z):z := + x y
test/1 => combine first later
!^ =>
    ! print test 7z
"#,
            "main.flx:1:",
            "division by zero",
        ),
        (
            r#"combine := \x -> (=>
    ignored := // x 0z
    \y -> y
)
second(x:z):z := ?! (?0)
test/1 =>
    @ =>
        combine
        .
        second
!^ =>
    ! print test 7z
"#,
            "main.flx:5:",
            "cannot unwrap ?0",
        ),
        (
            r#"missing:?z := ?0
test/1 : z->z => + . (@= // 1z 0z)
!^ =>
    ! print test (?! missing)
"#,
            "main.flx:4:",
            "cannot unwrap ?0",
        ),
        (
            r#"missing:?z := ?0
test/1 : z->z => ? (> . 0z) . (@= ?! missing)
!^ =>
    ! print test 7z
"#,
            "main.flx:2:",
            "cannot unwrap ?0",
        ),
        (
            r#"left(x:z):z := // x 0z
right(x:z):z := ?! (?0)
test/1:z->z =>
    @. =>
        left
        right
!^ =>
    ! print test 7z
"#,
            "main.flx:2:",
            "cannot unwrap ?0",
        ),
        (
            r#"missing:?(z->z) := ?0
test/1:z->z =>
    @. =>
        @= ?! missing
        @= // 1z 0z
!^ =>
    ! print test 7z
"#,
            "main.flx:4:",
            "cannot unwrap ?0",
        ),
    ] {
        let fixture = Fixture::new(source);
        let check = fixture.cli("check", "");
        assert!(
            check.status.success() && check.stdout.is_empty(),
            "{}",
            String::from_utf8_lossy(&check.stderr)
        );
        for mode in ["", "run-hir"] {
            let out = fixture.cli(mode, "");
            let diagnostic = String::from_utf8_lossy(&out.stderr);
            let first = diagnostic.lines().next().unwrap_or("");
            assert!(
                !out.status.success()
                    && out.stdout.is_empty()
                    && first.contains(primary)
                    && first.contains(cause),
                "{mode}: {diagnostic}"
            );
        }
    }
}

#[test]
fn rejects_ambiguous_trains_unsupported_heads_and_malformed_layout_before_execution() {
    for malformed in [
        "x/0 => .",
        "x/65 => .",
        "x/1z => .",
        "x/99999999999999999999999999999 => .",
        "x /1 => .",
        "x/2 => .",
        "x/2 => $0",
        "x/2 => $3",
        "x/1 => $1n",
        "x/1 => $ 1",
        "x/1 => $",
        "x/1 => + sq sq .",
        "x/1 => + .",
        "x/1 => dynamic .",
        "x/2 => @: $1 $2",
        "x/1 =>\n    @ =>\n        sq",
        "x/1 => @= + $1 2z",
        "x/1 => @= ! print \"capture is pure\"",
        "x/1 =>\n    +\n        .\n      .",
        "x/1 =>\n    @, =>\n        .",
        "x/1 =>\n    @. =>\n        .",
        "x/1 ==> * . .",
        "x/1 :=> * . .",
    ] {
        let fixture = Fixture::new(&format!(
            "sq(x:z):z := * x x\ndynamic := \\x -> x\n{malformed}\n!^ =>\n    ! print \"not run\"\n"
        ));
        for mode in ["check", "run-hir", ""] {
            let out = fixture.cli(mode, "");
            let diagnostic = String::from_utf8_lossy(&out.stderr);
            assert!(
                !out.status.success() && out.stdout.is_empty() && diagnostic.contains("main.flx:"),
                "{mode} {malformed:?}: {diagnostic}"
            );
        }
    }
}

#[test]
fn maximum_direct_arity_and_offside_combinator_width_are_admitted() {
    let arguments = (1..=64).map(|n| format!("{n}z")).collect::<Vec<_>>();
    let mut script =
        String::from("last/64 => $64\nnext(x:z):z := + x 1z\nchain/1:z->z =>\n    @. =>\n");
    for _ in 0..64 {
        script.push_str("        next\n");
    }
    script.push_str("pack/1 =>\n    @, =>\n");
    for n in &arguments {
        script.push_str(&format!("        {n}\n"));
    }
    script.push_str(&format!(
        "!^ =>\n    ! print (last {}, chain 1z, .1 (pack 0z), .64 (pack 0z))\n",
        arguments.join(" ")
    ));
    accepts_with_policies(&script, "(64, 65, 1, 64)\n");
    for sign in ["@,", "@."] {
        let operand = if sign == "@," { "1z" } else { "next" };
        let oversized = format!(
            "next(x:z):z := + x 1z\nx/1 =>\n    {sign} =>\n{}!^ =>\n    ! print \"not run\"\n",
            format!("        {operand}\n").repeat(65)
        );
        let out = Fixture::new(&oversized).cli("check", "");
        assert!(
            !out.status.success()
                && out.stdout.is_empty()
                && String::from_utf8_lossy(&out.stderr).contains("main.flx:"),
            "{sign}: {out:?}"
        );
    }
}

#[test]
fn generated_exact_specimens_agree_with_named_and_legacy_hir_in_all_modes() {
    let mut args = String::from("\n!^ =>\n");
    let mut expected = String::new();
    let mut state = 728_563_u32;
    for _ in 0..24 {
        let [a, b, c] = [0; 3].map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            i64::from(state % 100_001) - 50_000
        });
        args.push_str(&format!("    ! print affine {a}z {b}z {c}z\n"));
        expected.push_str(&format!("{}\n", a * b + c));
    }
    for definition in [
        "affine(a,b,c:z):z := + (* a b) c",
        "affine/3:z->z->z->z := (& =>\n    3: @* + (@* * $1 $2) $3\n)",
        "affine/3:z->z->z->z => + (* $1 $2) $3",
    ] {
        accepts_with_policies(&format!("{definition}{args}"), &expected);
    }
}

#[test]
fn elaborated_callable_arity_and_inferred_schemes_match_named_equivalents() {
    use flux_lang::{infer, resolve};
    use std::collections::BTreeMap;
    let alpha = |scheme: &str| {
        let mut segments = scheme.split('~');
        let mut canonical = segments.next().unwrap().to_owned();
        let mut names = BTreeMap::new();
        for suffix in segments {
            let (name, rest) = suffix.split_at(
                suffix
                    .find(|c: char| !c.is_ascii_alphanumeric())
                    .unwrap_or(suffix.len()),
            );
            let fresh = names.len();
            canonical.push('~');
            canonical.push_str(&names.entry(name).or_insert(fresh).to_string());
            canonical.push_str(rest);
        }
        canonical
    };
    let schemes = |src| {
        let parsed = flux_lang::parser::parse(src).unwrap();
        let resolved = resolve::resolve(&parsed).unwrap();
        let checked = infer::infer(&parsed, &resolved).unwrap();
        assert_eq!(
            parsed.identified_expressions().collect::<Vec<_>>(),
            flux_lang::parser::parse(src)
                .unwrap()
                .identified_expressions()
                .collect::<Vec<_>>()
        );
        ["copy", "second", "sq"]
            .into_iter()
            .map(|name| {
                let binding = resolved.symbols.iter().find(|s| s.name == name).unwrap();
                let arity = if name == "second" { 2 } else { 1 };
                assert_eq!(binding.kind, resolve::SymbolKind::Callable(arity));
                alpha(&checked.binding_type(binding.id).unwrap().to_string())
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        schemes("copy/1 => .\nsecond/2 => $2\nsq/1:~a->~a | num ~a => * . .\n"),
        schemes("copy(x) := x\nsecond(x,y) := y\nsq(x:~a):~a | num ~a := * x x\n")
    );
}

#[test]
fn repl_commits_canonical_callable_arities_across_submissions() {
    let out = piped_output(&mut flux(), b"copy/1 => .\n:type copy 2z\n:type @ . \"text\"\naffine/3 =>\n    +\n        * $1 $2\n        $3\n\naffine 2z 3z 4z\n:quit\n");
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"z\ns\n10 : z\n");
}

#[test]
fn source_and_expanded_depth_limits_report_diagnostics_instead_of_aborting() {
    let mut stacked = String::from("test/1:z->z =>\n");
    for depth in 0..4 {
        let margin = " ".repeat(4 + depth * 8);
        stacked.push_str(&format!("{margin}@. =>\n"));
        let operand = format!("{margin}    .\n");
        stacked.push_str(&operand.repeat(if depth < 3 { 63 } else { 64 }));
        if depth < 3 {
            stacked.push_str(&format!("{margin}    & =>\n"));
        }
    }
    stacked.push_str("!^ =>\n    ! print test 9z\n");
    let grouped = format!(
        "test/1 => {}.{}\n!^ =>\n    ! print test 9z\n",
        "(".repeat(100),
        ")".repeat(100)
    );
    for (source, fragment) in [
        (stacked, "expanded tacit expression depth limit exceeded"),
        (grouped, "tacit expression depth limit exceeded"),
    ] {
        let fixture = Fixture::new(&source);
        for mode in ["check", "run-hir", ""] {
            let out = fixture.cli(mode, "");
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.code() == Some(1)
                    && out.stdout.is_empty()
                    && err.contains("main.flx:")
                    && err.contains(fragment),
                "{mode}: {:?}: {err}",
                out.status
            );
        }
    }
}

#[test]
fn effectful_direct_operands_are_evaluated_left_to_right_once() {
    Fixture::new(
        r#"<< "io"
pair/2:?s->?s->(?s,?s) => @, $1 $2
!^ =>
    p := pair (^? ! io.readln) (^? ! io.readln)
    rest := ^? ! io.readln
    ! print (p,rest)
"#,
    )
    .accepts("left\nright\nafter\n", "((?1 left, ?1 right), ?1 after)\n");
}

#[test]
fn aliased_partial_applies_checked_prefix_and_defers_body_until_saturated() {
    accepts_with_policies(
        r#"publish(x:z,y:z):!(()^ioerr) := print (x, y)
first := @ &publish 7z
again := first

!^ =>
    ! print "before saturation"
    ! (@ first 8z)
    ! (@ again 9z)
"#,
        "before saturation\n(7, 8)\n(7, 9)\n",
    );
}
