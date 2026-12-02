use super::fixture::{rejects, Fixture};
use flux_lang::{hir_eval, semantic, RuntimeOptions};

fn modes(source: &str, output: &str) {
    Fixture::new(source).accepts("", output);
    let parsed = flux_lang::parser::parse(source).unwrap();
    let prepared =
        semantic::prepare(&parsed, semantic::Mode::Script).expect("typed HIR preparation");
    let hir = prepared.hir();
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..Default::default()
        };
        assert_eq!(
            hir_eval::run_with_options(hir, options).unwrap().stdout,
            output
        );
    }
}

#[test]
fn caret_values_are_pure_and_map_preserves_nested_context_and_failures() {
    modes(
        r#"
<< "res"
problem ::
    | missing s
increment(x:z):z := + x 1z
explodes(x:z):z := // x 0z
op(z0:z):?z := ?1 (+ z0 10z)
none:?z := ?0
error:z^problem := ^0 (missing "signal")
good:z^problem := ^1 4z
opt_with_null:?(?z) := ?1 none
nothing:?(?z) := @: &op none
nested:?(?z) := @: &op (?1 3z)
map_option: (z->z)->?z->?z := &@:
map_result: (z->z)->(z^problem)->(z^problem) := &@:
wrapped: (?z)^problem := @: &op good
wrap:z->(z^problem) := &^1
fail:problem->(z^problem) := &^0
isgood:(z^problem)->b := &^+
!^ =>
    ! print (good,error,^+ good,^+ error,res.ok good)
    ! print (@: &increment (?1 3z),@: &explodes none,op 3z,nothing,nested,opt_with_null)
    ! print (@: &increment good,@: &explodes error,@@ map_option (&increment,?1 2z))
    ! print (@@ map_result (&increment,good),wrapped)
    ! print (^= error =>
        missing text : 9z
    )
    ! print (@ wrap 6z,^+ (@ fail (missing "again")),@ isgood good)
"#,
        concat!(
            "(ok 4, err missing signal, 1b, 0b, 1b)\n",
            "(?1 4, ?0, ?1 13, ?0, ?1 ?1 13, ?1 ?0)\n",
            "(ok 5, err missing signal, ?1 3)\n",
            "(ok 5, ok ?1 14)\n9\n(ok 6, 0b, 1b)\n",
        ),
    );
}

#[test]
fn explicit_result_bind_keeps_error_type_and_flattens_only_one_layer() {
    modes(
        r#"
<< "res"
re ::
    | bad s
value:z^re := ^1 7z
failed:z^re := ^0 (bad "first")
step(x:z):(z^re)^re := ^1 (^1 (+ x 1z))
next(x:z):z^re := ^0 (bad "next")
invalid(x:z):z^re := ^1 (// x 0z)
bind:(z->z^re)->(z^re)->(z^re) := &res.bind
!^ =>
    ! print (res.bind &step value,res.bind &invalid failed,@@ bind (&next,value))
"#,
        "(ok ok 8, err bad first, err bad next)\n",
    );
}

#[test]
fn pure_mapping_may_return_actions_but_does_not_execute_them() {
    modes(
        r#"
boxed(x:z):(!(()^ioerr))^s := ^1 (print x)
source:z^s := ^1 3z
boxed_option:?(!(()^ioerr)) := @: &print (?1 5z)
boxed_result:(!(()^ioerr))^s := @: &print source
!^ =>
    ! print ^+ boxed_result
    ! print ?+ boxed_option
    ! print ^+ boxed 7z
"#,
        "1b\n1b\n1b\n",
    );
}

#[test]
fn result_constraints_and_retired_effect_spelling_are_checked() {
    rejects("x := ^1 7z", &["ambiguous fallible result"]);
    rejects("x := ^0 7z", &["ambiguous fallible result"]);
    rejects("x := ^+ (?1 7z)", &["unify"]);
    rejects(
        "f(x:z):z := x\ny := @: &f (print 3z)",
        &["cannot unify z with ()^ioerr"],
    );
    rejects("! =>\n    @> 1z", &["retired I/O operator"]);
    rejects(
        r#"<< "res"
one:z^s := ^1 3z
step(x:z):z^b := ^1 x
y:z^s := res.bind &step one"#,
        &["cannot unify b with s"],
    );
}

#[test]
fn power_and_result_operators_keep_separate_numeric_and_callback_operands() {
    let source = r#"
x:z^s := ^1 5z
y:z^s := ^0 "missing"
!^ =>
    ! print (** 12 2n,** 1q 2n,** 0.5q 2n,** (+/ [1z 2z]) 2n,** 0 2n,** (+ 1z 2z) 2n,^+ x,^+ y)
"#;
    let expected = "(144, 1, 1/4, 9, 0, 9, 1b, 0b)\n";
    modes(source, expected);
    let formatted = flux_lang::format_source(source).unwrap();
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    modes(&formatted, expected);
}

#[test]
fn contextual_operations_specialize_generic_callbacks_at_each_call() {
    modes(
        r#"
<< "res"
ap(f:~a->~b,x:?~a):?~b := @: f x
map(f:~a->~b,x:~a^~e):~b^~e := @: f x
chain(f:~a->~b^~e,x:~a^~e):~b^~e := res.bind f x
length(x:s):n := # x
qnegate:q->q := &-:
negate:z->z := &-:
wrap(x:~a):~a^s := ^1 x
num:z^s := ^1 4z
string:s^s := ^1 "ab"
!^ =>
    ! print (ap &length (?1 "abc"),ap qnegate (?1 2q),@: &-: (?1 2q))
    ! print (map &length string,map negate num)
    ! print (chain &wrap string,chain &wrap num)
"#,
        "(?1 3, ?1 -2, ?1 -2)\n(ok 2, ok -4)\n(ok ab, ok 4)\n",
    );
}

#[test]
fn map_and_bind_do_not_rewrite_original_failure_provenance() {
    let source = r#"
<< "res"
original:z^s := ^0 "original location"
step(x:z):z^s := ^1 (// x 0z)
keep(x:z):z := // x 0z
mapped:z^s := @: &keep original
bound:z^s := res.bind &step mapped
!^ =>
    value := ^? bound
    ()
"#;
    let parsed = flux_lang::parser::parse(source).unwrap();
    let prepared =
        semantic::prepare(&parsed, semantic::Mode::Script).expect("typed HIR preparation");
    let hir = prepared.hir();
    for optimize in [false, true] {
        let error = hir_eval::run_with_options(
            hir,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap_err();
        let diagnostic = error.structured().unwrap();
        assert_eq!(
            diagnostic.category,
            flux_lang::diagnostic::Category::RuntimeOperational
        );
        assert_eq!(diagnostic.primary.start, source.find("^0").unwrap());
        assert!(diagnostic.message.contains("original location"));
        assert_eq!(diagnostic.related.len(), 1);
        assert_eq!(diagnostic.related[0].span.start, source.find("^?").unwrap());
    }
}

#[test]
fn contextual_unit_uses_the_expected_outer_constructor() {
    let source = r#"
optional : ?z := @1 5z
outcome : z^s := @1 6z
pending : !z := @1 7z
singleton : [z] := @1 8z
by_ref : z -> [z] := &@1
wrap : ~a -> ?~a => @1 .
applied : ?z := @ &@1 10z
nested : ?[z] := @1 singleton
inc(z0:z):z := + z0 1z
mapper : z -> ?z := @. &@1 &inc
!^ =>
    ! print (optional, outcome, ! pending, singleton)
    ! print (@ by_ref 9z, wrap "text", applied, nested, @ mapper 11z)
"#;
    Fixture::canonical(source).accepts(
        "",
        "(?1 5, ok 6, 7, [8])\n([9], ?1 text, ?1 10, ?1 [8], ?1 12)\n",
    );
}

#[test]
fn contextual_unit_requires_an_expected_context_and_checks_the_payload() {
    rejects("unit := @1 5z", &["ambiguous", "@1", "result context"]);
    rejects("unit := @1 (?1 5z)", &["ambiguous", "@1"]);
    rejects("unit := &@1", &["ambiguous", "@1"]);
    rejects("unit : z := @1 5z", &["@1", "found z"]);
    rejects("unit : [z] := @1 \"text\"", &["unify", "z", "s"]);
}

#[test]
fn contextual_action_unit_is_strict_and_does_not_force_a_nested_action() {
    let source = r#"
nested : !(!(()^ioerr)) := @1 (print "later")
!^ =>
    first := ! nested
    ! print "before"
    ! first
    second := ! nested
    ! second
"#;
    Fixture::canonical(source).accepts("", "before\nlater\nlater\n");
    let strict =
        Fixture::canonical("pending : !z := @1 (// 1z 0z)\n!^ =>\n    ! print \"not reached\"\n");
    for mode in ["", "run-hir"] {
        let output = strict.cli(mode, "");
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("zero"));
    }
}

#[test]
fn contextual_unit_preserves_authored_failure_and_partial_application() {
    let caller = Fixture::canonical(
        r#"<< "./units.flx" : units
answer : z^s := ^ =>
    unused : ?z := @1 (^: "stop")
    7z
partial : z -> ?z := units.offset 10z
!^ =>
    ! print (answer, @ partial 2z)
"#,
    );
    caller.write(
        "units.flx",
        r#">> (offset)
offset/1 : z -> z -> ?z := \n -> \x -> @1 (+ n x)
"#,
    );
    caller.accepts("", "(err stop, ?1 12)\n");
}

#[test]
fn shared_partial_contexts_keep_concrete_constructor_hints_and_short_circuit() {
    modes(
        r#"
<< "res"
<< "opt"
bad(x:z):z := // x 0z
bad_optional(x:z):?z := ?1 (bad x)
bad_result(x:z):z^s := ^1 (bad x)
to_optional(x:z):?z := ?1 (+ x 1z)
to_result(x:z):z^s := ^1 (+ x 1z)
none:?z := ?0
failed:z^s := ^0 "original"
success : d^s := ^1 1
unit : d -> d^s := &^1
sequence : z -> [z] := &@1
stopped : z^s := ^ =>
    unused : ?z := ?1 (^: "stopped")
    9z
!^ =>
    ! print (success, @ unit 2, @ sequence 3z, stopped)
    ! print (opt.map bad none, opt.bind bad_optional none, res.map bad failed, res.bind bad_result failed)
    ! print (opt.bind to_optional (?1 5z), res.bind to_result (^1 7z))
"#,
        "(ok 1, ok 2, [3], err stopped)\n(?0, ?0, err original, err original)\n(?1 6, ok 8)\n",
    );
}

#[test]
fn shared_sequence_pure_retains_its_logical_work_boundary() {
    use super::fixture::{assert_canonical_runtime_fault, assert_canonical_runtime_success};

    let source = "single : [z] := @1 3z\n!^ =>\n    ! print single\n";
    assert_canonical_runtime_fault(
        source,
        &[("FLUX_MAX_WORK", "10")],
        b"",
        "prototype execution limit exhausted",
    );
    assert_canonical_runtime_success(source, &[("FLUX_MAX_WORK", "11")], "[3]\n");
}

#[test]
fn unannotated_direct_map_defaults_to_sequence_but_evidence_can_choose_optional() {
    let source = r#"
increment(x:z):z := + x 1z
default(x) := @: increment x
generic(f: ~a -> ~b, x: ~m[~a]): ~m[~b] | functor ~m := @: f x
!^ =>
    ! print (default [2z 5z], generic &increment (?1 2z))
"#;
    modes(source, "([3 6], ?1 3)\n");
}
