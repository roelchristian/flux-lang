use super::fixture::Fixture;

fn effects(source: &str) -> Fixture {
    let fixture = Fixture::canonical(source);
    for (file, contents) in [
        (
            "optional-t.flx",
            include_str!("../../examples/modules/effects/optional-t.flx"),
        ),
        (
            "optional-transformer.flx",
            include_str!("../../examples/modules/effects/optional-transformer.flx"),
        ),
        (
            "result-t.flx",
            include_str!("../../examples/modules/effects/result-t.flx"),
        ),
        (
            "result-transformer.flx",
            include_str!("../../examples/modules/effects/result-transformer.flx"),
        ),
        (
            "reader-t.flx",
            include_str!("../../examples/modules/effects/reader-t.flx"),
        ),
        (
            "state-t.flx",
            include_str!("../../examples/modules/effects/state-t.flx"),
        ),
        (
            "composition.flx",
            include_str!("../../examples/modules/effects/composition.flx"),
        ),
    ] {
        fixture.write(file, contents);
    }
    fixture
}

#[test]
fn optional_transformer_dispatch_is_lexical_across_aliases_and_call_styles() {
    let fixture = effects(
        r#"
<< "./optional-t.flx" : opt
<< "./optional-t.flx" : alias

inject(x: ~a): ~m[~a] | applicative ~m := @1 x
combine(f: ~m[~a -> ~b], x: ~m[~a]): ~m[~b] | applicative ~m := @:: f x
chain(f: ~a -> ~m[~b], x: ~m[~a]): ~m[~b] | monad ~m := @>> f x
map(f: ~a -> ~b, x: ~m[~a]): ~m[~b] | functor ~m := @: f x

inc(x: z): z := + x 1z
spread(x: z): opt.optional_t[[_], z] := alias.wrap [?1 x ?1 (+ x 10z)]
unreachable(x: z): opt.optional_t[[_], z] := opt.pure (// x 0z)
none : opt.optional_t[[_], z] := opt.wrap [?0]
one : alias.optional_t[[_], z] := @1 2z
function : alias.optional_t[[_], z -> z] := inject &inc
first_class : (z -> z) -> opt.optional_t[[_], z] -> alias.optional_t[[_], z] := &@:

!^ =>
    ! print (opt.unwrap (map &inc one), opt.unwrap (combine function one))
    ! print (alias.unwrap (chain &spread one), alias.unwrap (@>> unreachable none))
    ! print (opt.unwrap (@@ first_class (&inc, one)))
"#,
    );
    fixture.accepts("", "([?1 3], [?1 3])\n([?1 2 ?1 12], [?0])\n[?1 3]\n");
}

#[test]
fn result_transformer_preserves_first_failure_and_can_choose_a_nested_head() {
    let fixture = effects(
        r#"
<< "./optional-t.flx" : opt
<< "./result-t.flx" : res

inc(x: z): z := + x 1z
bad : !((z -> z) ^ s) := ! =>
    mark := ! print "function"
    ^0 "first"

argument : !(z ^ s) := ! =>
    mark := ! print "argument"
    ^1 7z

next(x: z): res.result_t[!_, s, z] := res.pure (// x 0z)
failed := @>> next (@:: (res.wrap bad) (res.wrap argument))

raw : !(?(z ^ s)) := ! =>
    mark := ! print "nested"
    ?1 (^1 9z)

-- res.wrap infers the fixed OptionalT head from its operand.
nested := res.wrap (opt.wrap raw)
generic(f: ~a -> ~b, x: ~m[~a]): ~m[~b] | functor ~m := @: f x
mapped := generic &inc nested

!^ =>
    ! print "constructed"
    ! print (! (res.unwrap failed))
    ! print (! (opt.unwrap (res.unwrap mapped)))
    ! print (! (opt.unwrap (res.unwrap mapped)))
"#,
    );
    fixture.accepts(
        "",
        "constructed\nfunction\nerr first\nnested\n?1 ok 10\nnested\n?1 ok 10\n",
    );
}

#[test]
fn reader_and_state_apply_share_environment_or_thread_state_explicitly() {
    let fixture = effects(
        r#"
<< "./reader-t.flx" : rd
<< "./state-t.flx" : st

plus(x: z, y: z): z := + x y
reader_fn(env: z): ?(z -> z) := ?1 (@ &plus env)
reader_arg(env: z): ?z := ?1 (* env 10z)
read_both := @:: (rd.wrap &reader_fn) (rd.wrap &reader_arg)

state_fn(initial: z): !((z -> z), z) := ! =>
    mark := ! print "function state"
    (@ &plus initial, + initial 3z)
state_arg(initial: z): !(z, z) := ! =>
    mark := ! print "argument state"
    (initial, * initial 2z)
advance := @:: (st.wrap &state_fn) (st.wrap &state_arg)
pending := st.run advance 7z

!^ =>
    ! print (rd.run read_both 3z, rd.run read_both 7z)
    ! print "not forced"
    ! print (! pending)
    ! print (! pending)
"#,
    );
    fixture.accepts("", "(?1 33, ?1 77)\nnot forced\nfunction state\nargument state\n(17, 20)\nfunction state\nargument state\n(17, 20)\n");
}

#[test]
fn composition_is_applicative_without_becoming_a_monad() {
    let fixture = effects(
        r#"
<< "./composition.flx" : cp
inc(x: z): z := + x 1z
f : cp.compose[?_, [_], z -> z] := @1 &inc
x : cp.compose[?_, [_], z] := cp.wrap (?1 [2z 3z])
!^ =>
    ! print (cp.unwrap (@:: f x))
"#,
    );
    fixture.accepts("", "?1 [3 4]\n");

    let absent_bind = effects(
        r#"
<< "./composition.flx" : cp
step(x: z): cp.compose[?_, [_], z] := cp.pure x
before : cp.compose[?_, [_], z] := cp.pure 9z
after := @>> step before
"#,
    );
    let failure = absent_bind.cli("check", "");
    assert!(!failure.status.success());
    assert!(failure.stdout.is_empty());
    let error = String::from_utf8_lossy(&failure.stderr);
    assert!(error.contains("@>>") || error.contains("monad"), "{error}");
}

#[test]
fn base_applicative_is_enough_for_optional_injection_but_not_application() {
    let setup = r#"
<< "./composition.flx" : cp
<< "./optional-t.flx" : opt

inc(x: z): z := + x 1z
seed : cp.compose[?_, [_], z] := cp.pure 2z
base_function : cp.compose[?_, [_], z -> z] := cp.pure &inc
infer_pure(x: ~m[~a], value: ~a): opt.optional_t[~m, ~a] | applicative ~m := @1 value
one := infer_pure seed 2z
f := infer_pure base_function &inc
"#;
    let pass = effects(&format!(
        "{setup}\n!^ =>\n    ! print (cp.unwrap (opt.unwrap one))\n"
    ));
    pass.accepts("", "?1 [?1 2]\n");

    let fail = effects(&format!("{setup}\ninvalid := @:: f one\n"));
    let failure = fail.cli("check", "");
    assert!(!failure.status.success());
    assert!(failure.stdout.is_empty());
    let error = String::from_utf8_lossy(&failure.stderr);
    assert!(error.contains("monad"), "{error}");
}

#[test]
fn transformer_order_decides_whether_failure_returns_state() {
    let fixture = effects(
        r#"
<< "./result-t.flx" : res
<< "./state-t.flx" : st

bump(state: z): ((), z) ^ s := ^1 ((), + state 5z)
stop(unit: (), state: z): (z, z) ^ s := ^0 "halt"
state_outside := @>> (\ unit -> st.wrap (@ &stop unit)) (st.wrap &bump)

fail_with_state(state: z): ?((z ^ s), z) := ?1 (^0 "halt", + state 5z)
continue(value: z, state: z): ?((z ^ s), z) := ?1 (^1 (// value 0z), state)
result_outside := @>> (\ value -> res.wrap (st.wrap (@ &continue value))) (res.wrap (st.wrap &fail_with_state))

!^ =>
    ! print (st.run state_outside 0z)
    ! print (st.run (res.unwrap result_outside) 0z)
"#,
    );
    fixture.accepts("", "err halt\n?1 (err halt, 5)\n");
}

#[test]
fn counted_lifting_and_monadic_pipeline_preserve_transformer_suspension() {
    let fixture = effects(
        r#"
<< "./result-t.flx" : res

left : !(z ^ s) := ! =>
    mark := ! print "left"
    ^1 3z

right : !(z ^ s) := ! =>
    mark := ! print "right"
    ^1 4z

observe(x: z): !(z ^ s) := ! =>
    mark := ! print x
    ^1 (+ x 1z)

step(x: z): res.result_t[!_, s, z] := res.wrap (observe x)
total := @::2 + (res.wrap left) (res.wrap right)
pipeline := |>> =>
    total
    step
    step

!^ =>
    ! print "constructed"
    ! print (! (res.unwrap pipeline))
    ! print (! (res.unwrap pipeline))
"#,
    );
    fixture.accepts(
        "",
        "constructed\nleft\nright\n7\n8\nok 9\nleft\nright\n7\n8\nok 9\n",
    );
}
