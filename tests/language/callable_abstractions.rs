//! Anonymous callable construction, n-ary abstraction, lexical captures and saturation.
use super::fixture::{rejects, Fixture};
use crate::support::{flux, piped_output, script_command};
use flux_lang::{format_source, parser::needs_continuation};
use std::process::Output;

fn run(fixture: &Fixture, mode: &str, generic: bool) -> Output {
    let mut command = script_command(fixture.path(), [mode], "main.flx");
    crate::support::configure_execution(&mut command, generic, &[]);
    command.output().unwrap()
}

fn accepts(fixture: &Fixture, expected: &[u8]) {
    fixture.accepts_with_policies(std::str::from_utf8(expected).unwrap());
}

#[test]
fn existing_contextual_operators_can_construct_reusable_anonymous_functions() {
    let fixture = Fixture::new(
        r#"<< "opt" : option

sq => * . .
next(x: z): ?z := ?1 (+ x 1z)
map := &(@: sq)
predicate := &(?: (> . 0z))
window := &(@[] 3n +/)
fold := &(/: + 0z)
scan := &(\: + 0z)
context := &(@>> next)
traverse := &(@>/ next)
callback := &sq
aliased := &(option.map callback)
compat := @ (@@ &@>[] (3n, &+/)) [1z 2z 3z 4z]

!^ =>
    ! print (@ map [2z -3z 4z], @ predicate [-4z 5z 0z 8z], @ window [1z 2z 3z 4z])
    ! print (@ fold [1z 2z 3z], @ scan [1z 2z 3z], @ context (?1 5z))
    ! print (@ traverse [1z 4z], @ aliased (?1 8z), compat)
"#,
    );
    accepts(
        &fixture,
        b"([4 9 16], [5 8], [6 9])\n(6, [0 1 3 6], ?1 6)\n(?1 [2 5], ?1 64, [6 9])\n",
    );
}

#[test]
fn neighbourhoods_share_anonymous_contextual_construction() {
    let fixture = Fixture::new(
        r#"xs := [1z 2z 3z 4z 5z]
total := &+/
prefix := &(@[ +/)
suffix := &(@] +/)
block := &(@][ 3n +/)
prefix_layout := & =>
    @[
        total
width := 3n
block_captured := &(@][ (@= width) (@= total))

!^ =>
    ! print (@ prefix xs, @ suffix xs, @ block xs)
    ! print (@ prefix_layout xs, @ block_captured xs)
"#,
    );
    accepts(
        &fixture,
        b"([1 3 6 10 15], [15 14 12 9 5], [6 9])\n([1 3 6 10 15], [6 9])\n",
    );
}

fn work(output: &Output) -> u64 {
    assert!(output.status.success(), "{output:?}");
    let profile = String::from_utf8_lossy(&output.stderr);
    profile
        .lines()
        .find_map(|line| line.strip_prefix("work_units\t"))
        .unwrap_or_else(|| panic!("no work counter in profile: {profile}"))
        .parse()
        .expect("numeric work counter")
}

#[test]
fn canonical_callback_values_have_no_implicit_unary_wrapper() {
    let fixture = Fixture::new("");
    let mut counts = Vec::new();
    for constructor in [
        "&(@: cb)",
        "&1:(@: cb)",
        "& =>\n    @: cb",
        "&1: =>\n    @: cb",
        "&(@: &(@ cb .))",
    ] {
        fixture.write(
            "main.flx",
            &format!(
                "cb := &(+ . 1z)\nmapped : [z] -> [z] := {constructor}\n!^ =>\n    ! print (@ mapped [1z 2z 3z 4z 5z])\n"
            ),
        );
        let result = run(&fixture, "profile", true);
        assert_eq!(result.stdout, b"[2 3 4 5 6]\n");
        counts.push(work(&result));
    }
    assert!(
        counts[..4].iter().all(|&value| value == counts[0]),
        "{counts:?}"
    );
    assert!(counts[4] > counts[0], "{counts:?}");
}

#[test]
fn inferred_anonymous_callbacks_defer_enclosing_local_lookup() {
    for (constructor, deferred) in [
        ("&(@: cb)", true),
        ("& =>\n            @: cb", true),
        ("&1:(@: cb)", false),
        ("&1: =>\n            @: cb", false),
    ] {
        let fixture = Fixture::new(&format!(
            r#"cb := &(+ . 100z)
probe(u: ()): [z] :=
    xs : [z] := []
    before := later xs
    cb := &(+ . 1z)
    later(xs: [z]): [z] :=
        mapped := {constructor}
        @ mapped xs
    before

!^ =>
    ! print probe ()
"#,
        ));
        if deferred {
            accepts(&fixture, b"[]\n");
        } else {
            let output = run(&fixture, "check", true);
            assert!(!output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .contains("local `cb` is read before its initializer has finished"),
                "{output:?}"
            );
        }
    }
}

#[test]
fn capturing_width_and_callback_constructs_before_invocation_in_written_order() {
    let fixture = Fixture::new(
        r#"width := 2n
make_callback(n: z): [z] -> z := \xs -> + (+/ xs) n
rolling := &(@[] (@= width) (@= make_callback 10z))

!^ =>
    ! print (@ rolling [1z 2z 3z 4z], @ rolling [3z 5z 8z])
"#,
    );
    accepts(&fixture, b"([13 15 17], [18 23])\n");

    for (width, authored_line) in [("// 1n 0n", "main.flx:1:"), ("2n", "main.flx:3:")] {
        fixture.write(
            "main.flx",
            &format!(
                r#"width(x: ()): n := {width}
callback(x: ()): [z] -> z :=
    broken := // 1z 0z
    \xs -> + (+/ xs) broken

!^ =>
    ! print "before construction"
    held := &(@[] (@= width ()) (@= callback ()))
    ! print "after construction"
"#,
            ),
        );
        let check = run(&fixture, "check", false);
        assert!(check.status.success(), "{check:?}");
        let output = run(&fixture, "run-hir", false);
        assert_eq!(output.stdout, b"before construction\n");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains("division by zero"),
            "{error}"
        );
        assert!(error.contains(authored_line), "{error}");
    }
}

#[test]
fn capture_neither_reads_outer_holes_nor_implicitly_freezes_configuration() {
    for (source, expected) in [
        (
            "width := 2n\nrolling := &(@[] width +/)\n!^ =>\n    ! print (@ rolling [1z 2z 3z])\n",
            "cannot unify",
        ),
        (
            "rolling := &(@[] (@= # _) +/)\n",
            "a computed capture cannot access tacit arguments",
        ),
    ] {
        let fixture = Fixture::new(source);
        let output = run(&fixture, "check", false);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{output:?}"
        );
    }

    // A nested explicit abstraction inside a capture owns its own holes.
    let fixture = Fixture::new(
        r#"rolling := &(@[] (@= @@ &(+ _ _) (1n, 1n)) +/)

!^ =>
    ! print (@ rolling [1z 2z 3z])
"#,
    );
    accepts(&fixture, b"[3 5]\n");
}

#[test]
fn callback_reification_preserves_failure_origin_and_action_suspension() {
    let fixture = Fixture::new(
        r#"action_cb := &(print _)
handler : [z] -> [!(()^ioerr)] := &(@: action_cb)
actions := @ handler [1z 2z]
unsafe_cb := &(// 1z _)
maybe : ?z -> ?z := &(@: unsafe_cb)
absent : ?z := ?0

!^ =>
    ! print "cached"
    ! print (@ maybe absent)
    ! (?! .: 1n actions)
    ! (?! .: 2n actions)
"#,
    );
    accepts(&fixture, b"cached\n?0\n1\n2\n");

    let mut original = None;
    for constructor in ["&(@: cb)", "&1:(@: cb)", "& =>\n    @: cb"] {
        fixture.write(
            "main.flx",
            &format!(
                "cb := &(// 1z _)\nmapped := {constructor}\n\n!^ =>\n    ! print \"before\"\n    ! print (@ mapped [1z 0z])\n"
            ),
        );
        let output = run(&fixture, "run-hir", false);
        assert!(
            !output.status.success() && output.stdout == b"before\n",
            "{output:?}"
        );
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("main.flx:1:") && error.contains("division by zero"),
            "{error}"
        );
        if let Some(expected) = &original {
            assert_eq!(&output.stderr, expected);
        } else {
            original = Some(output.stderr);
        }
    }
}

#[test]
fn compact_and_layout_anonymous_functions_have_the_same_behavior() {
    for (square, affine, hold, nested) in [
        (
            "&(* . .)",
            "&2:(+ (* $1 $2) (@= + bias 1z))",
            "&(@= print \"deferred\")",
            "&(@: &(* . .))",
        ),
        (
            "& =>\n    * . .",
            "&2: =>\n    + (* $1 $2) (@= + bias 1z)",
            "& =>\n    @= print \"deferred\"",
            "& =>\n    @: &(* . .)",
        ),
    ] {
        Fixture::new(
            &r#"
bias := 7z
square: z -> z := SQUARE
affine/1: z -> z -> z := AFFINE
hold := HOLD
map_squares: [z] -> [z] := NESTED
!^ =>
    bias := 100z
    add_bias := affine 3z
    pending := @ hold ()
    ! print (@ square -3z, @ add_bias 4z, @ map_squares [1z 2z -3z], bias)
    ! pending
"#
            .replace("SQUARE", square)
            .replace("AFFINE", affine)
            .replace("HOLD", hold)
            .replace("NESTED", nested),
        )
        .accepts("", "(9, 20, [1 4 9], 100)\ndeferred\n");
    }
}

#[test]
fn compact_tacit_is_lexically_scoped_and_module_local() {
    let fixture = Fixture::new(
        r#"
<< "./geometry.flx" : geometry
step/1 => + . 10z
map_points/1 : [z] -> [z] => @: &(step .)
!^ =>
    ! print (geometry.square 5z, @ geometry.second 1z, map_points [1z 3z])
"#,
    );
    fixture.write(
        "geometry.flx",
        r#"
>> (square, second)
step/1 => + . 1z
square/1 : z -> z := &(* . .)
second : z -> z := @ &2:(step $2) 0z
"#,
    );
    fixture.accepts("", "(25, 2, [11 13])\n");
}

#[test]
fn compact_tacit_uses_normal_diagnostics_and_preserves_legacy_reference() {
    for (body, message) in [
        ("&()", "expected tacit operand"),
        ("&( + . )", "missing tacit operand"),
        ("&(* . . .)", "unexpected additional tacit operand"),
        ("&(* . .", "expected `)`"),
        ("&0:(.)", "tacit arity"),
        ("&65:($1)", "tacit arity"),
        ("&2z:($1)", "tacit arity"),
        ("&-2:($1)", "tacit arity"),
        ("&2:($3)", "outside arity"),
        ("&2:(.)", "bare `.` needs a unary"),
        ("&2:(@= $1)", "cannot access tacit arguments"),
        ("&2: ($1)", "not a referenceable callable"),
    ] {
        rejects(&format!("f := {body}"), &[message]);
    }
    Fixture::new(
        r#"
step/1 => + . 1z
left := &step
right := &(step)
identity := &.
valid64 := &64:($64)
!^ =>
    ! print (@ left 1z, @ right 2z, @ identity 4z)
"#,
    )
    .accepts("", "(2, 3, 4)\n");
}

#[test]
fn compact_tacit_keeps_eager_construction_and_delays_curried_bodies() {
    let source = r#"
fatal(x:z):z := // x 0z
choose : z -> z -> z := &2:(fatal $2)
!^ =>
    held := @ choose 2z
    ! print "partial"
    ! print (@ held 4z)
"#;
    let fixture = Fixture::new(source);
    for mode in ["", "run-hir"] {
        let run = fixture.cli(mode, "");
        assert!(!run.status.success(), "{run:?}");
        assert_eq!(run.stdout, b"partial\n");
        assert!(String::from_utf8_lossy(&run.stderr).contains("division by zero"));
    }

    let early = Fixture::new(
        r#"
f := &2:(? 1b $1 (@= // 1z 0z))
!^ =>
    ! print "not reached"
"#,
    );
    assert!(early.cli("check", "").status.success());
    for mode in ["", "run-hir"] {
        let run = early.cli(mode, "");
        assert!(!run.status.success() && run.stdout.is_empty(), "{run:?}");
        assert!(String::from_utf8_lossy(&run.stderr).contains("division by zero"));
    }
}

#[test]
fn compact_delimiters_keep_formatter_idempotence_and_repl_continuations() {
    let source = r#"
add : z -> z -> z := &2:(
+ $1
  -- Keep adjacency and this comment.
 $2)
sq : z -> z := &(* . .)
!^ =>
    ! print (@ (@ add 3z) (@ sq 4z))
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    assert!(formatted.contains("&2:(") && formatted.contains("&(* . .)"));
    assert!(formatted.contains("-- Keep adjacency and this comment."));
    Fixture::new(&formatted).accepts("", "19\n");

    assert!(needs_continuation("add := &2:(+ $1"));
    assert!(!needs_continuation("add := &2:(+ $1 $2)"));
    let repl = piped_output(
        &mut flux(),
        b"add : z -> z -> z := &2:(\n    + $1 $2\n)\n@ (@ add 3z) 5z\n:quit\n",
    );
    assert!(repl.status.success() && repl.stderr.is_empty(), "{repl:?}");
    assert_eq!(repl.stdout, b"8 : z\n");
}

#[test]
fn compact_prefix_is_an_explicit_tacit_scope_for_nested_layout() {
    let source = r#"
sum_pair : z -> z -> z := &2:(@ =>
    +
    $1
    $2
)
triple/1 : z -> z => + . &(* . 2z)
!^ =>
    ! print (@ (@ sum_pair 23z) 42z, triple 8z)
"#;
    let formatted = format_source(source).unwrap();
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    Fixture::new(&formatted).accepts("", "(65, 24)\n");
}

#[test]
fn compact_and_layout_lower_to_the_same_checked_operations() {
    use flux_lang::semantic;

    let checked = |unary: &str, binary: &str| {
        let source = format!(
            "sq: q -> q := {unary}\nf: q -> q -> q := {binary}\n!^ =>\n    ! print (@ (@ f 7q) 5q)\n"
        );
        let program = flux_lang::parser::parse(&source).unwrap();
        let prepared = semantic::prepare(&program, semantic::Mode::Script).unwrap();
        prepared
            .hir()
            .arena
            .iter()
            .map(|node| {
                (
                    node.ty.clone(),
                    node.lift_mode,
                    format!("{:?}", node.kind),
                    format!("{:?}", node.evidence),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        checked("&(* . .)", "&2:(+ (@ sq $1) $2)"),
        checked("& =>\n    * . .", "&2: =>\n    + (@ sq $1) $2")
    );
}

#[test]
fn omitted_unary_arity_is_fixed_and_hoisted() {
    let source = r#"
run/1 : z -> z => twice .
twice : z -> z => + . .
make(x: z): z :=
    before := local x
    local =>
        +
            *
                .
                .
            2z
    + before (twice x)
inner := (=>
    twice => + . 10z
    twice 6z
)
compat/1 : z -> z => + . 1z
two/2 : z -> z -> z => + $1 $2
!^ =>
    ! print (run 5z, make 3z, inner, compat 8z, two 7z 3z)
"#;
    let formatted = flux_lang::format_source(source).unwrap();
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    Fixture::new(&formatted).accepts("", "(10, 17, 16, 9, 10)\n");
    rejects("f/1 => $2", &["outside arity 1"]);
    rejects("f : z => .", &["callable arity"]);
    Fixture::new("f : ~a -> ~a | num ~a => + . .\n!^ =>\n    ! print (f 7z, f 3q)\n")
        .accepts("", "(14, 6)\n");
}

#[test]
fn unary_shorthand_exports_and_repl_diagnostics_keep_declaration_context() {
    let fixture = Fixture::new(
        r#"
<< "./ops.flx" : ops
!^ =>
    ! print (ops.next 3z, ops.call 8z)
"#,
    );
    fixture.write(
        "ops.flx",
        r#"
>> (next, call)
call : z -> z => next .
next : z -> z => + . 1z
"#,
    );
    fixture.accepts("", "(4, 9)\n");

    let repl = piped_output(
        &mut flux(),
        b"plus_one => + . 1z\nplus_one 6z\nsquare : z -> z =>\n    * . .\n\nsquare 5z\n:quit\n",
    );
    assert!(repl.status.success() && repl.stderr.is_empty(), "{repl:?}");
    assert_eq!(repl.stdout, b"7 : z\n25 : z\n");
}

#[test]
fn implicit_unary_marker_does_not_claim_nominal_record_bodies() {
    let example = r#"
point ::
    x : z
    y : z
vector(n: z): point :=
    double => + . .
    point =>
        x := n
        y := double n
table := #[
    point =>
        x := 1z
        y := 2z
    point =>
        x := 3z
        y := 4z
]
!^ =>
    ! print (.x (vector 5z), .y (vector 5z), .y table)
"#;
    Fixture::new(example).accepts("", "(5, 10, [2 4])\n");

    let repl = piped_output(
        &mut flux(),
        b"rec ::\n    x : z\n\nrec =>\n    x := 7z\n\n:quit\n",
    );
    assert!(repl.status.success() && repl.stderr.is_empty(), "{repl:?}");
    assert!(String::from_utf8_lossy(&repl.stdout).contains("7"));
}

#[test]
fn independent_projections_preserve_heterogeneous_arguments_and_generalize() {
    Fixture::new(
        r#"
first/2 := (& =>
    2: $1
)
second := (& =>
    2: $2
)
! =>
    (^ =>
        ^? ! print (first 7 "unused",first "x" 9,@ (@ second 0) 1b,@ (@ second "a") [9])
        ()
    )
"#,
    )
    .accepts("", "(7, x, 1b, [9])\n");
}

#[test]
fn constants_capture_lexically_and_do_not_run_suspended_actions() {
    Fixture::new(
        r#"
k := 10
f := (& =>
    1: @* + $1 (@= k)
)
action := (& =>
    1: @= print "action"
)
! =>
    (^ =>
        k := 20
        ^? ! print @ f 2
        a := @ action 99
        ^? ! a
        ()
    )
"#,
    )
    .accepts("", "12\naction\n");
}

#[test]
fn expansive_constants_are_eager_not_generalized_and_body_waits_for_saturation() {
    let early = Fixture::new(
        r#"
f := (& =>
    2: @* + $1 (@= // 1 0)
)
! =>
    (^ =>
        ^? ! print ( @ f 1 )
        ()
    )
"#,
    );
    for mode in ["", "run-hir"] {
        let o = early.cli(mode, "");
        assert!(!o.status.success() && o.stdout.is_empty());
        assert!(String::from_utf8_lossy(&o.stderr).contains("zero"));
    }
    Fixture::new(
        r#"
bad(x:z):z := // x 0
f := (& =>
    2: @. bad $2
)
! =>
    (^ =>
        p := @ f 1
        ^? ! print "partial"
        ()
    )
"#,
    )
    .accepts("", "partial\n");
    rejects(
        r#"
choose(x) := x
f := (& =>
    1: @= @ &choose (\x -> x)
)
g := @ f 0
one := @ g 1
two := @ g "text"
"#,
        &["cannot unify"],
    );
}

#[test]
fn nested_composition_and_generalized_forks_match_named_functions() {
    Fixture::new(
        r#"
sq/1 := (& =>
    @* * . .
)
s(a,b,c) := + a + b c
t/3 := (& =>
    3: @=>
        s
        @. sq $1
        @. sq $2
        @. sq $3
)
sub2/2 := (& =>
    2: @* - $2 $1
)
after/2 := (& =>
    2: @. sq (@* - $1 $2)
)
named(a,b,c:q):q := + (sq a) + (sq b) (sq c)
! =>
    (^ =>
        ^? ! print (== (t 2q 3q 4q) (named 2q 3q 4q),sub2 10 3,after 8 3)
        ()
    )
"#,
    )
    .accepts("", "(1b, -7, 25)\n");
}

#[test]
fn named_arity_is_independent_of_tacit_arity() {
    Fixture::new(
        r#"
add/1:z->z->z := (& =>
    2: @* + $1 $2
)
neg_add/2:z->z->z := (& =>
    2: @. (& =>
        -:
    ) (@* + $1 $2)
)
! =>
    (^ =>
        ^? ! print (@ (add 12) 8,neg_add 2 3)
        ()
    )
"#,
    )
    .accepts("", "(20, -5)\n");
}

#[test]
fn local_module_exports_report_direct_arity() {
    let f = Fixture::new(
        r#"
<< "./f.flx" : f
! =>
    (^ =>
        ^? ! print (f.second "unused" 3)
        ()
    )
"#,
    );
    f.write(
        "f.flx",
        ">> (second)\nsecond/2 : ~a->~b->~b := (& =>\n    2: $2\n)",
    );
    f.accepts("", "3\n");
}

#[test]
fn branches_execute_left_to_right_before_the_combiner() {
    let f = Fixture::new(
        r#"
lhs(x:z):z := // x 0z
rhs(x:z):z := ?! (?0)
combine(x,y:z):z := // x 0z
fold/2 := (& =>
    2: @=>
        combine
        @. lhs $1
        @. rhs $2
)
! =>
    (^ =>
        ^? ! print (fold 1 2)
        ()
    )
"#,
    );
    for mode in ["", "run-hir"] {
        let out = f.cli(mode, "");
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let diag = String::from_utf8_lossy(&out.stderr);
        assert!(diag.contains("division by zero"), "{diag}");
        assert!(diag.contains(":2:"), "{diag}");
    }
}

#[test]
fn invalid_contextual_tokens_have_static_diagnostics_and_pipeline_still_works() {
    for s in [
        "f := (& =>\n    0: .\n)",
        "f := (& =>\n    2z: $1\n)",
        "f := (& =>\n    2: $0\n)",
        "f := (& =>\n    2: $3\n)",
        "f := (& =>\n    2: $1z\n)",
        "f := (& =>\n    2: $ 1\n)",
        "f := (& =>\n    2: .\n)",
        "f := (& =>\n    2: @? + $1\n)",
        "f := (& =>\n    2: @{ + }\n)",
        "f := (& =>\n    1: @= ! print 3\n)",
    ] {
        let f = Fixture::new(s);
        let out = f.cli("check", "");
        assert!(!out.status.success(), "unexpected acceptance: {s}");
        assert!(!out.stderr.is_empty(), "{s}");
    }
    Fixture::new(
        r#"
f/2 := (& =>
    2: @* + $1 $2
)
! =>
    (^ =>
        ^? ! print (| =>
            1
            f $ 2
        )
        ()
    )
"#,
    )
    .accepts("", "3\n");
}

#[test]
fn formatter_keeps_contextual_adjacency_and_ordinary_compact_tokens() {
    let f = Fixture::new(
        r#"
tri(a,b,c) := + a + b c
p/2 := (&2: =>
    @ =>
        tri
        $1
        $2
        @= 3
)
! =>
    (^ =>
        ^? ! print p 1 2
        ()
    )
"#,
    );
    let out = f.cli("fmt", "");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    for token in ["$1", "$2", "@=", "@ =>"] {
        assert!(text.contains(token), "{text}");
    }
    f.write("main.flx", &text);
    let result = flux()
        .args(["fmt", "--check", "main.flx"])
        .current_dir(f.path())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    f.accepts("", "6\n");
    let ordinary = Fixture::new(
        "f := @(=>\n    &.\n) 7\n! =>\n    (^ =>\n        ^? ! print f\n        ()\n    )",
    );
    ordinary.accepts("", "7\n");
}
