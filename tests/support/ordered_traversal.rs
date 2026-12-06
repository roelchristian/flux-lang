pub(crate) struct Case {
    pub(crate) source: &'static str,
    pub(crate) stdout: &'static str,
}

pub(crate) const BOX: &str = r#"box[~a] ::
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

const BUNDLE: &str = r#"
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
"#;

pub(crate) const STRICT_CALLS: Case = Case {
    source: r#"
<< "./strict.flx" : opt
<< "./strict.flx" : alias

traverse(f: ~a -> ~m[~b], source: [~a]): ~m[[~b]] | traversal ~m := @>/ f source
choose/2 : (~a -> ~m[~b]) -> ~t[~a] -> ~m[~t[~b]] | traversable ~t, traversal ~m := &@>/
gather/1 : ~t[~m[~a]] -> ~m[~t[~a]] | traversable ~t, traversal ~m := &@//

visit(x: z): opt.box[z] := opt.wrap (? (= x 9z) ?0 (?1 (// 8z x)))
never(x: z): opt.box[z] := opt.wrap (?1 (// x 0z))
select : (z -> alias.box[z]) -> [z] -> opt.box[[z]] := &@>/
collect : [opt.box[z]] -> alias.box[[z]] := &@//

absent : [alias.box[z]] := [opt.wrap ?0 opt.wrap (?1 3z)]
empty : [alias.box[z]] := []
injected : alias.box[[z]] := @>/ &@1 [7z]
fallible : z^s := ^0 "source"
successful : z^s := ^1 2z
missing : ?z := ?0
present : ?opt.box[z] := ?1 (visit 4z)

!^ =>
    ! print (.value (@>/ visit [4z 2z]))
    ! print (.value (traverse &visit [9z 0z]))
    ! print (.value (@@ select (&never, [])))
    ! print (.value (@ collect absent))
    ! print (.value (@// empty))
    ! print (.value injected)
    ! print (.value (@>/ never missing), .value (choose &never fallible))
    ! print (.value (choose &visit successful), .value (gather present))
"#,
    stdout: "?1 [2 4]\n?0\n?1 []\n?0\n?1 []\n?1 [7]\n(?1 ?0, ?1 err source)\n(?1 ok 4, ?1 ?1 2)\n",
};

pub(crate) const ACTION_CALLS: Case = Case {
    source: r#"
<< "./suspended.flx" : ac

traverse(f: ~a -> ~m[~b], source: [~a]): ~m[[~b]] | traversal ~m := @>/ f source
choose/2 : (~a -> ~m[~b]) -> ~t[~a] -> ~m[~t[~b]] | traversable ~t, traversal ~m := &@>/
gather/1 : ~t[~m[~a]] -> ~m[~t[~a]] | traversable ~t, traversal ~m := &@//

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
chosen := choose &visit (?1 6z)
gathered := gather (?1 (visit 7z))

!^ =>
    ! print "constructed"
    ! print (! (.value watched))
    ! print (! (.value watched))
    ! print (! (.value second))
    ! print (! (.value plans))
    ! print (! (.value chosen))
    ! print (! (.value gathered))
"#,
    stdout:
        "constructed\n1\n2\n[11 12]\n1\n2\n[11 12]\n5\n[15]\n3\n4\n[13 14]\n6\n?1 16\n7\n?1 17\n",
};

pub(crate) const NOMINAL_CALLS: Case = Case {
    source: r#"
<< "./suspended.flx" : ac
<< "./bundle.flx" : bundle

work(x: z): !z := ! =>
    mark := ! print x
    * x 2z

visit(x: z): ac.box[z] := ac.wrap (work x)
traversed := @>/ visit (bundle.wrap [3z 4z])
collected := @// (bundle.wrap [visit 5z visit 6z])
via(f: ~a -> ac.box[~b], source: ~t[~a]): ac.box[~t[~b]] | traversable ~t := @>/ f source
via_ref/2 : (~a -> ac.box[~b]) -> ~t[~a] -> ac.box[~t[~b]] | traversable ~t := &@>/
gather(xs: ~t[ac.box[~a]]): ac.box[~t[~a]] | traversable ~t := @// xs
gather_ref/1 : ~t[ac.box[~a]] -> ac.box[~t[~a]] | traversable ~t := &@//
lexical(f: ~a -> ~m[~b], source: ~t[~a]): ~m[~t[~b]] | traversable ~t, traversal ~m := @>/ f source

!^ =>
    ! print "constructed"
    ! print (bundle.items (! (.value traversed)))
    ! print (bundle.items (! (.value collected)))
    ! print (! (.value (via &visit [7z])))
    ! print (bundle.items (! (.value (via &visit (bundle.wrap [8z])))))
    ! print (bundle.items (! (.value (via_ref &visit (bundle.wrap [9z])))))
    ! print (! (.value (gather [visit 10z])))
    ! print (bundle.items (! (.value (gather (bundle.wrap [visit 11z])))))
    ! print (bundle.items (! (.value (gather_ref (bundle.wrap [visit 12z])))))
    ! print (bundle.items (! (.value (lexical &visit (bundle.wrap [13z])))))
"#,
    stdout: "constructed\n3\n4\n[6 8]\n5\n6\n[10 12]\n7\n[14]\n8\n[16]\n9\n[18]\n10\n[20]\n11\n[22]\n12\n[24]\n13\n[26]\n",
};

pub(crate) fn write_modules(mut write: impl FnMut(&str, &str)) {
    write("strict.flx", &BOX.replace("CARRIER", "?~a"));
    write("suspended.flx", &BOX.replace("CARRIER", "!~a"));
    write("bundle.flx", BUNDLE);
}
