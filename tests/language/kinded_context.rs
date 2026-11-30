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
fn wrong_kinds_and_unsupported_qualifiers_are_not_registered() {
    for (source, diagnostic) in [
        (
            LIB.replace("functor tagged[2]", "functor tagged[1]"),
            "valid payload position",
        ),
        (
            LIB.replace(
                "tagged[~m, ~b] :=\n    wrap",
                "tagged[~m, ~b] | eq ~a :=\n    wrap",
            ),
            "keeping any independently quantified fixed arguments unchanged",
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

const CONDITIONAL: &str = r#">> (wrapper, wrap, unwrap)
wrapper[~m/1, ~a] ::
    value : ~m[~a]
wrap(value: ~m[~a]): wrapper[~m, ~a] := wrapper =>
    value := value
unwrap(x: wrapper[~m, ~a]): ~m[~a] := .value x
map_wrapped(f: ~a -> ~b, x: wrapper[~m, ~a]): wrapper[~m, ~b] | functor ~m :=
    wrap (@: f (unwrap x))
functor wrapper[2] ::
    map := &map_wrapped
"#;

#[test]
fn conditional_functor_discharges_nested_and_abstract_fixed_head_requirements() {
    let fixture = Fixture::canonical(
        r#"<< "./wrapper.flx" : w
<< "./wrapper.flx" : alias

lift(f: ~a -> ~b, x: ~g[~a]): ~g[~b] | functor ~g := @: f x
direct(f: ~a -> ~b, x: w.wrapper[~m, ~a]): w.wrapper[~m, ~b] | functor ~m := @: f x
indirect(f: ~a -> ~b, x: w.wrapper[~m, ~a]): w.wrapper[~m, ~b] | functor ~m := lift f x
inc(x: z): z := + x 1z
ordinary : w.wrapper[?_, z] := alias.wrap (?1 4z)
nested := w.wrap ordinary
ref : (z -> z) -> w.wrapper[?_, z] -> alias.wrapper[?_, z] := &@:
!^ =>
    ! print (w.unwrap (direct &inc ordinary))
    ! print (w.unwrap (indirect &inc ordinary))
    ! print (w.unwrap (@ (@ ref &inc) ordinary))
    ! print (w.unwrap (w.unwrap (lift &inc nested)))
"#,
    );
    fixture.write("wrapper.flx", CONDITIONAL);
    fixture.accepts("", "?1 5\n?1 5\n?1 5\n?1 5\n");
}

#[test]
fn conditional_functor_rejects_an_underlying_constructor_without_evidence() {
    for use_ in [
        "@: &inc source",
        "lift &inc source",
        "@: &inc (w.wrap source)",
    ] {
        let source = format!(
            r#"<< "./wrapper.flx" : w
unmapped[~a] ::
    | hold ~a
inc(x: z): z := + x 1z
lift(f: ~a -> ~b, x: ~g[~a]): ~g[~b] | functor ~g := @: f x
source := w.wrap (hold 4z)
bad := {use_}
"#
        );
        let f = Fixture::canonical(&source);
        f.write("wrapper.flx", CONDITIONAL);
        let out = f.cli("check", "");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && out.stdout.is_empty(), "{stderr}");
        assert!(stderr.contains("does not satisfy functor"), "{stderr}");
    }
}

#[test]
fn conditional_functor_requires_the_abstract_evidence_in_the_callers_signature() {
    for call in ["@: f x", "lift f x"] {
        let source = format!(
            r#"<< "./wrapper.flx" : w
lift(f: ~a -> ~b, x: ~g[~a]): ~g[~b] | functor ~g := @: f x
bad(f: ~a -> ~b, x: w.wrapper[~m, ~a]): w.wrapper[~m, ~b] := {call}
"#
        );
        let f = Fixture::canonical(&source);
        f.write("wrapper.flx", CONDITIONAL);
        let out = f.cli("check", "");
        assert!(!out.status.success() && out.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("functor"), "{stderr}");
    }
}

#[test]
fn nominal_map_can_require_a_stronger_capability_of_its_fixed_head() {
    let setup = r#"<< "./wrapper.flx" : w
lift(f: ~a -> ~b, x: ~g[~a]): ~g[~b] | functor ~g := @: f x
inc(x: z): z := + x 1z
source := w.wrap (?1 4z)
"#;
    let conditional = CONDITIONAL.replace("| functor ~m :=", "| monad ~m :=");
    let accepted = Fixture::canonical(&format!(
        "{setup}result := @: inc source\n!^ =>\n    ! print (w.unwrap result)\n"
    ));
    accepted.write("wrapper.flx", &conditional);
    accepted.accepts("", "?1 5\n");

    // The inner wrapper is a Functor but has no registered Monad instance.
    for call in ["@: inc nested", "lift &inc nested"] {
        let rejected = Fixture::canonical(&format!(
            "{setup}nested := w.wrap source\nresult := {call}\n"
        ));
        rejected.write("wrapper.flx", &conditional);
        let out = rejected.cli("check", "");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && out.stdout.is_empty(), "{stderr}");
        assert!(stderr.contains("does not satisfy monad"), "{stderr}");
    }
}
