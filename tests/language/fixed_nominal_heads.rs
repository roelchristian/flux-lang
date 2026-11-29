//! An explicit payload slot leaves a nominal constructor's other arguments fixed.
use super::fixture::Fixture;

const LIB: &str = r#">> (tag, fields)
tag[~l, ~a, ~r] ::
    | packed ~l ~a ~r

map_tag(f: ~a -> ~b, x: tag[~l, ~a, ~r]): tag[~l, ~b, ~r] := ?= x =>
    packed l v r : packed l (@ f v) r

functor tag[2] ::
    map := &map_tag

fields(x: tag[~l, ~a, ~r]): (~l, ~a, ~r) := ?= x =>
    packed l v r : (l, v, r)
"#;

const MAIN: &str = r#"<< "./tag.flx" : t
<< "./tag.flx" : same

lift(f: ~a -> ~b, x: ~m[~a]): ~m[~b] | functor ~m := @: f x
via(f: ~a -> ~b, x: t.tag[~l, ~a, ~r]): t.tag[~l, ~b, ~r] := lift f x
render(x: z): s := $"n={x}"
x : t.tag[s, z, n] := same.packed "key" 3z 5n
direct : t.tag[s, s, n] := @: &render x
typed : (z -> s) -> same.tag[s, z, n] -> t.tag[s, s, n] := &@:
partial := @ typed &render
generic : t.tag[s, s, n] := via &render x

!^ =>
    ! print (t.fields direct, same.fields (@ partial x), t.fields generic)
"#;

#[test]
fn mapped_payload_preserves_fixed_argument_order_through_aliases_and_witnesses() {
    let f = Fixture::canonical(MAIN);
    f.write("tag.flx", LIB);
    f.accepts("", "((key, n=3, 5), (key, n=3, 5), (key, n=3, 5))\n");
}

#[test]
fn ambiguous_position_and_specialized_fixed_arguments_are_rejected() {
    for (src, fragment) in [
        (
            LIB.replace("tag[2] ::\n    map :=", "tag ::\n    map :="),
            "valid payload position",
        ),
        (LIB.replace("tag[2] ::", "tag[0] ::"), "positive integer"),
        (
            LIB.replace("tag[2] ::", "tag[4] ::"),
            "valid payload position",
        ),
        (
            LIB.replace(
                "x: tag[~l, ~a, ~r]): tag[~l, ~b, ~r]",
                "x: tag[s, ~a, ~r]): tag[s, ~b, ~r]",
            ),
            "fixed arguments unchanged",
        ),
        (
            LIB.replace(
                "x: tag[~l, ~a, ~r]): tag[~l, ~b, ~r]",
                "x: tag[~a, ~a, ~r]): tag[~a, ~b, ~r]",
            ),
            "fixed arguments unchanged",
        ),
    ] {
        let f = Fixture::canonical(&src);
        let out = f.cli("check", "");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && out.stdout.is_empty(), "{src}");
        assert!(stderr.contains(fragment), "{fragment}: {stderr}");
    }
}

#[test]
fn a_constructor_witness_cannot_change_its_fixed_arguments() {
    let source = r#"<< "./tag.flx" : t

lift(f: ~a -> ~b, x: ~m[~a]): ~m[~b] | functor ~m := @: f x
inc(x: z): z := + x 1z
x : t.tag[s, z, n] := t.packed "key" 3z 5n
bad : t.tag[z, z, n] := lift &inc x
"#;
    let f = Fixture::canonical(source);
    f.write("tag.flx", LIB);
    let out = f.cli("check", "");
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("cannot unify"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_reader_instance_applies_and_binds_under_one_fixed_environment() {
    let source = r#"
reader[~env, ~a] ::
    run/1 : ~env -> ~a

from(f: ~env -> ~a): reader[~env, ~a] :=
    reader =>
        run := f

run(m: reader[~env, ~a], env: ~env): ~a := @ (.run m) env

put(x: ~a): reader[~env, ~a] := from (\ ignored -> x)
map(f: ~a -> ~b, m: reader[~env, ~a]): reader[~env, ~b] :=
    from (\ env -> @ f (run m env))
apply(mf: reader[~env, ~a -> ~b], mx: reader[~env, ~a]): reader[~env, ~b] :=
    from (\ env -> @ (run mf env) (run mx env))
bind(f: ~a -> reader[~env, ~b], m: reader[~env, ~a]): reader[~env, ~b] :=
    from (\ env -> run (@ f (run m env)) env)

monad reader ::
    bind := &bind
applicative reader[2] ::
    pure := &put
    apply := &apply
functor reader[2] ::
    map := &map

inject(x: ~a): ~m[~a] | applicative ~m := @1 x
run_ap(f: ~m[~a -> ~b], x: ~m[~a]): ~m[~b] | applicative ~m := @:: f x
run_bind(f: ~a -> ~m[~b], x: ~m[~a]): ~m[~b] | monad ~m := @>> f x
measure(x: s): n := # x
next(i: n): reader[s, s] := @1 $"value={i}"

mapper : reader[s, s -> n] := @1 &measure
value : reader[s, s] := inject "hello"
count : reader[s, n] := run_ap mapper value
reply : reader[s, s] := run_bind &next count

!^ =>
    ! print (run count "unused", run reply "unused")
"#;
    Fixture::canonical(source).accepts("", "(5, value=5)\n");
    let mismatched = source.replace("applicative reader[2] ::", "applicative reader[1] ::");
    let out = Fixture::canonical(&mismatched).cli("check", "");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && out.stdout.is_empty(), "{stderr}");
    assert!(stderr.contains("payload position must agree"), "{stderr}");
}
