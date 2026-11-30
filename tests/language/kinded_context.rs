//! A fixed constructor argument is retained during nominal Functor dispatch.
use super::fixture::Fixture;

const LIB: &str = r#">> (tagged, wrap, fields)
tagged[~m/1, ~a] ::
    meta : ~m[z]
    item : ~a
wrap(meta: ~m[z], item: ~a): tagged[~m, ~a] := tagged =>
    meta := meta
    item := item
fields(x: tagged[~m, ~a]): (~m[z], ~a) := (.meta x, .item x)
map_tag(f: ~a -> ~b, x: tagged[~m, ~a]): tagged[~m, ~b] :=
    wrap (.meta x) (@ f (.item x))
functor tagged[2] ::
    map := &map_tag
"#;

#[test]
fn fixed_head_survives_direct_and_polymorphic_nominal_map() {
    let fixture = Fixture::canonical(
        r#"<< "./tag.flx" : t
<< "./tag.flx" : alias

lift(f: ~a -> ~b, x: ~g[~a]): ~g[~b] | functor ~g := @: f x
inc(x: z): z := + x 1z
up : t.tagged[?_, z] := alias.wrap (?1 7z) 4z
down : alias.tagged[[_], z] := t.wrap [6z 9z] 2z
map : (z -> z) -> t.tagged[?_, z] -> alias.tagged[?_, z] := &@:
failure : z^s := ^0 "kept"
fixed := t.wrap failure 3z

!^ =>
    ! print (t.fields (@: &inc up))
    ! print (t.fields (@ (@ map &inc) up))
    ! print (alias.fields (lift &inc down))
    ! print (t.fields (lift &inc fixed))
"#,
    );
    fixture.write("tag.flx", LIB);
    fixture.accepts("", "(?1 7, 5)\n(?1 7, 5)\n([6 9], 3)\n(err kept, 4)\n");
}

#[test]
fn wrong_kind_or_qualified_methods_are_not_registered() {
    for (source, diagnostic) in [
        (
            LIB.replace("functor tagged[2]", "functor tagged[1]"),
            "valid payload position",
        ),
        (
            LIB.replace(
                "tagged[~m, ~b] :=\n    wrap",
                "tagged[~m, ~b] | functor ~m :=\n    wrap",
            ),
            "unqualified",
        ),
        (
            LIB.replace(
                "x: tagged[~m, ~a]): tagged[~m, ~b]",
                "x: tagged[~m, ~a]): tagged[?_, ~b]",
            ),
            "fixed arguments unchanged",
        ),
    ] {
        let out = Fixture::canonical(&source).cli("check", "");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && out.stdout.is_empty(), "{stderr}");
        assert!(stderr.contains(diagnostic), "{diagnostic}: {stderr}");
    }
}

#[test]
fn unconditional_capabilities_do_not_require_a_capability_of_the_fixed_head() {
    Fixture::canonical(
        r#"
tag[~m/1, ~a] ::
    value : ~a
    consume/1 : ~m[z] -> ()
point(x: ~a): tag[~m, ~a] := tag =>
    value := x
    consume := (\ ignored -> ())
map_tag(f: ~a -> ~b, x: tag[~m, ~a]): tag[~m, ~b] := point (@ f (.value x))
ap_tag(f: tag[~m, ~a -> ~b], x: tag[~m, ~a]): tag[~m, ~b] := map_tag (.value f) x
bind_tag(f: ~a -> tag[~m, ~b], x: tag[~m, ~a]): tag[~m, ~b] := @ f (.value x)
functor tag[2] ::
    map := &map_tag
applicative tag[2] ::
    pure := &point
    apply := &ap_tag
monad tag[2] ::
    bind := &bind_tag

inject(x: ~a): ~g[~a] | applicative ~g := @1 x
apply(f: ~g[~a -> ~b], x: ~g[~a]): ~g[~b] | applicative ~g := @:: f x
bind(f: ~a -> ~g[~b], x: ~g[~a]): ~g[~b] | monad ~g := @>> f x
inc(x: z): z := + x 1z
next(x: z): tag[!_, z] := @1 (* x 2z)
mf : tag[!_, z -> z] := @1 &inc
x : tag[!_, z] := inject 3z
y : tag[!_, z] := apply mf x
zv : tag[!_, z] := bind &next y

!^ =>
    ! print (.value x, .value y, .value zv)
"#,
    )
    .accepts("", "(3, 4, 8)\n");
}
