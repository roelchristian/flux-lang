use super::fixture::Fixture;

const BASE: &str = r#"box[~a] ::
    value : CARRIER

>> (box, wrap)

wrap(value: CARRIER): box[~a] := box =>
    value := value

map(f: ~a -> ~b, x: box[~a]): box[~b] := wrap (@: f (.value x))
pure(x: ~a): box[~a] := wrap (@1 x)
ap(f: box[~a -> ~b], x: box[~a]): box[~b] := wrap (@:: (.value f) (.value x))

functor box ::
    map := &map

applicative box ::
    pure := &pure
    apply := &ap

traversal box ::
    value
"#;

fn fixture(source: &str) -> Fixture {
    let fixture = Fixture::canonical(source);
    fixture.write("strict.flx", &BASE.replace("CARRIER", "?~a"));
    fixture.write("suspended.flx", &BASE.replace("CARRIER", "!~a"));
    fixture
}

#[test]
fn strict_wrapper_traverses_and_collects_at_the_native_short_circuit_boundary() {
    let fixture = fixture(
        r#"
<< "./strict.flx" : opt
<< "./strict.flx" : alias

traverse(f: ~a -> ~m[~b], source: [~a]): ~m[[~b]] | traversal ~m := @>/ f source

visit(x: z): opt.box[z] := opt.wrap (? (= x 9z) ?0 (?1 (// 8z x)))
never(x: z): opt.box[z] := opt.wrap (?1 (// x 0z))
select : (z -> alias.box[z]) -> [z] -> opt.box[[z]] := &@>/
collect : [opt.box[z]] -> alias.box[[z]] := &@//

absent : [alias.box[z]] := [opt.wrap ?0 opt.wrap (?1 3z)]
empty : [alias.box[z]] := []
injected : alias.box[[z]] := @>/ &@1 [7z]

!^ =>
    ! print (.value (@>/ visit [4z 2z]))
    ! print (.value (traverse &visit [9z 0z]))
    ! print (.value (@@ select (&never, [])))
    ! print (.value (@ collect absent))
    ! print (.value (@// empty))
    ! print (.value injected)
"#,
    );
    fixture.accepts("", "?1 [2 4]\n?0\n?1 []\n?0\n?1 []\n?1 [7]\n");
}

#[test]
fn action_wrapper_keeps_callback_construction_and_effects_suspended_and_replays() {
    let fixture = fixture(
        r#"
<< "./suspended.flx" : ac

traverse(f: ~a -> ~m[~b], source: [~a]): ~m[[~b]] | traversal ~m := @>/ f source

work(x: z): !z := ! =>
    mark := ! print x
    + x 10z

visit(x: z): ac.box[z] := ac.wrap (work x)
never(x: z): ac.box[z] := ac.wrap (@1 (// x 0z))
ref : (z -> ac.box[z]) -> [z] -> ac.box[[z]] := &@>/

not_forced := @>/ never [1z]
watched := traverse &visit [1z 2z]
partial := @ ref &visit
second := @ partial [5z]
plans := @// [visit 3z visit 4z]

!^ =>
    ! print "constructed"
    ! print (! (.value watched))
    ! print (! (.value watched))
    ! print (! (.value second))
    ! print (! (.value plans))
"#,
    );
    fixture.accepts(
        "",
        "constructed\n1\n2\n[11 12]\n1\n2\n[11 12]\n5\n[15]\n3\n4\n[13 14]\n",
    );
}

#[test]
fn nominal_structure_keeps_the_checked_effect_wrapper_when_delegating() {
    let fixture = fixture(
        r#"
<< "./suspended.flx" : ac
<< "./bundle.flx" : bundle

work(x: z): !z := ! =>
    mark := ! print x
    * x 2z

visit(x: z): ac.box[z] := ac.wrap (work x)
traversed := @>/ visit (bundle.wrap [3z 4z])
collected := @// (bundle.wrap [visit 5z visit 6z])

!^ =>
    ! print "constructed"
    ! print (bundle.items (! (.value traversed)))
    ! print (bundle.items (! (.value collected)))
"#,
    );
    fixture.write(
        "bundle.flx",
        r#"
>> (bundle, wrap, items)
bundle[~a] ::
    items : [~a]
wrap(xs: [~a]): bundle[~a] := bundle =>
    items := xs
items(x: bundle[~a]): [~a] := .items x
map(f: ~a -> ~b, x: bundle[~a]): bundle[~b] := wrap (@: f (.items x))
fold(f: ~b -> ~a -> ~b, seed: ~b, x: bundle[~a]): ~b := /: f seed (.items x)
traverse(f: ~a -> ~m[~b], x: bundle[~a]): ~m[bundle[~b]] | traversal ~m :=
    @: &wrap (@>/ f (.items x))
functor bundle ::
    map := &map
foldable bundle ::
    fold := &fold
traversable bundle ::
    traverse := &traverse
"#,
    );
    fixture.accepts("", "constructed\n3\n4\n[6 8]\n5\n6\n[10 12]\n");
}

#[test]
fn registration_does_not_follow_from_applicative_or_accept_unsealed_carriers() {
    let consumer = r#"
<< "./strict.flx" : opt
visit(x: z): opt.box[z] := opt.wrap (?1 x)
bad := @>/ visit [1z]
"#;
    let declared = BASE.replace("CARRIER", "?~a");
    for (source, diagnostic) in [
        (
            declared.replace("traversal box ::\n    value\n", ""),
            "needs a concrete supported context",
        ),
        (
            declared.replace(
                "applicative box ::\n    pure := &pure\n    apply := &ap\n",
                "",
            ),
            "requires a separate explicit Applicative",
        ),
        (
            declared.replace("    value : ?~a", "    value : ?(?~a)"),
            "containing the payload in Optional or Action",
        ),
        (
            format!("{declared}\ntraversal box ::\n    value\n"),
            "duplicate ordered traversal declaration",
        ),
    ] {
        let fixture = Fixture::canonical(consumer);
        fixture.write("strict.flx", &source);
        let checked = fixture.cli("check", "");
        let stderr = String::from_utf8_lossy(&checked.stderr);
        assert!(
            !checked.status.success() && checked.stdout.is_empty(),
            "{stderr}"
        );
        assert!(stderr.contains(diagnostic), "{stderr}");
    }
}
