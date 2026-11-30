//! Checked source Functor coherence and direct/indirect dispatch.
use super::fixture::Fixture;

const TREE: &str = r#">> (tree, specimen, leaves)

tree[~a] ::
    | leaf ~a
    | node tree[~a] tree[~a]

-- This eager initializer must work despite the implicit witness dependency.

inc(x: z): z := + x 1z
specimen : tree[z] := @: &inc (node (leaf 2z) (node (leaf 4z) (leaf 6z)))

functor tree ::
    map := &tree_map

tree_map(f: ~a -> ~b, t: tree[~a]): tree[~b] :=
    run(value) := @ f value
    ?= t =>
        leaf x   : leaf (run x)
        node l r : node (tree_map f l) (tree_map f r)

leaves(t: tree[~a]): [~a] := ?= t =>
    leaf x   : [x]
    node l r : +: (leaves l) (leaves r)
"#;

const GENERIC: &str = r#">> (lift, lift_ref)

lift(f: ~a -> ~b, input: ~m[~a]): ~m[~b] | functor ~m := @: f input
lift_ref(f: ~a -> ~b): ~m[~a] -> ~m[~b] | functor ~m := @ &@: f
"#;

const POSITIVE: &str = r#"<< "./tree.flx" : t
<< "./tree.flx" : same
<< "./generic.flx" : generic

decorate(x: z): s := $"leaf={x}"
small(x: s): b := < (# x) 8n
long(x: s): n := # x

direct : t.tree[s] := @: &decorate t.specimen
reference : (z -> s) -> same.tree[z] -> same.tree[s] := &@:
partial := @ reference &decorate
first_class : t.tree[s] := @ partial same.specimen
generic_value : t.tree[b] := generic.lift &small direct
forwarded : t.tree[s] -> t.tree[n] := generic.lift_ref &long

!^ =>
    ! print (t.leaves t.specimen, t.leaves direct, t.leaves first_class)
    ! print (t.leaves generic_value, t.leaves (@ forwarded direct))
"#;

const OTHER: &str = r#">> (tree, specimen)

tree[~a] ::
    | leaf ~a
    | node tree[~a] tree[~a]

specimen : tree[z] := leaf 88z
"#;

const CAPTURE: &str = r#"box[~a] ::
    | boxed ~a

root_gate : b := 1b

mapper(f: ~a -> ~b, box: box[~a]): box[~b] := ?= box =>
    boxed item : ? root_gate (boxed (@ f item)) (boxed (@ f item))

functor box ::
    map := &mapper
"#;

const DUPLICATE: &str = r#"box[~a] ::
    | boxed ~a

mapper(f: ~a -> ~b, box: box[~a]): box[~b] := ?= box =>
    boxed item : boxed (@ f item)

functor box ::
    map := &mapper

functor box ::
    map := &mapper
"#;

const NON_POLYMORPHIC: &str = r#"box[~a] ::
    | boxed ~a

mapper(f: ~a -> ~a, box: box[~a]): box[~a] := ?= box =>
    boxed item : boxed (@ f item)

functor box ::
    map := &mapper
"#;

const ORPHAN: &str = r#"<< "./other.flx" : foreign

map_tree(f: ~a -> ~b, x: foreign.tree[~a]): foreign.tree[~b] := ?= x =>
    foreign.leaf v   : foreign.leaf (@ f v)
    foreign.node l r : foreign.node (map_tree f l) (map_tree f r)

functor foreign.tree ::
    map := &map_tree
"#;

const QUALIFIER: &str = r#"box[~a] ::
    | boxed ~a

mapper(f: ~a -> ~b, box: box[~a]): box[~b] | eq ~a := ?= box =>
    boxed item : boxed (@ f item)

functor box ::
    map := &mapper
"#;

const NO_APPLICATIVE: &str = r#"<< "./tree.flx" : t
pure(x: ~a): ~m[~a] | applicative ~m := @1 x
a : t.tree[z] := pure 7z
"#;

const NO_FALLBACK: &str = r#"<< "./tree.flx" : original
<< "./other.flx" : unregistered
inc(x: z): z := + x 1z
bad := @: &inc unregistered.specimen
"#;

const NO_FALLBACK_GENERIC: &str = r#"<< "./tree.flx" : original
<< "./other.flx" : unregistered
<< "./generic.flx" : generic
inc(x: z): z := + x 1z
bad := generic.lift &inc unregistered.specimen
"#;

const MISSING_QUALIFIER: &str = r#"lift(f: ~a -> ~b, input: ~m[~a]): ~m[~b] := @: f input
"#;

const LOCAL_SCHEMA: &str = r#"!^ =>
    box[~a] ::
        | boxed ~a
    mapper(f: ~a -> ~b, x: box[~a]): box[~b] := ?= x =>
        boxed item : boxed (@ f item)
    functor box ::
        map := &mapper
    ()
"#;

fn nominal_fixture(source: &str) -> Fixture {
    let fixture = Fixture::canonical(source);
    fixture.write("tree.flx", TREE);
    fixture.write("generic.flx", GENERIC);
    fixture.write("other.flx", OTHER);
    fixture
}

#[test]
fn source_instance_is_coherent_across_imports_and_pinned_early() {
    nominal_fixture(POSITIVE).accepts(
        "",
        "([3 5 7], [leaf=3 leaf=5 leaf=7], [leaf=3 leaf=5 leaf=7])\n([1b 1b 1b], [6 6 6])\n",
    );
}

#[test]
fn a_nominal_functor_is_not_an_implicit_or_unchecked_instance() {
    for (source, hint) in [
        (CAPTURE, "cannot capture another root binding"),
        (DUPLICATE, "duplicate Functor"),
        (NON_POLYMORPHIC, "distinct ~a and ~b"),
        (
            ORPHAN,
            "functor owner must be declared in this source module",
        ),
        (QUALIFIER, "explicit unqualified"),
        (NO_APPLICATIVE, "does not satisfy applicative"),
        (NO_FALLBACK, "expected a sequence or table"),
        (NO_FALLBACK_GENERIC, "does not satisfy functor"),
        (MISSING_QUALIFIER, "lacks functor"),
        (LOCAL_SCHEMA, "invalid expression token `functor`"),
    ] {
        let out = nominal_fixture(source).cli("check", "");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && out.stdout.is_empty(), "{source}");
        assert!(
            stderr.contains(hint),
            "{source}
expected {hint}: {stderr}"
        );
    }
}

#[test]
fn eager_instances_use_lexical_helpers_and_other_nominal_instances() {
    let fixture = Fixture::canonical(
        r#"<< "./layer.flx" : layer
<< "./layer.flx" : same

!^ =>
    ! print (layer.read layer.eager, same.read same.eager)
"#,
    );
    fixture.write(
        "layer.flx",
        r#">> (inner, outer, read, eager)

inner[~a] ::
    | wrap_inner ~a

outer[~a] ::
    | wrap_outer inner[~a] inner[~a]

inc(x: z): z := + x 1z
eager : outer[z] := @: &inc (wrap_outer (wrap_inner 4z) (wrap_inner 8z))

functor inner ::
    map := &inner_map

functor outer ::
    map := &outer_map

inner_map(f: ~a -> ~b, x: inner[~a]): inner[~b] := ?= x =>
    wrap_inner v : wrap_inner (apply_again f v 2n)

outer_map(f: ~a -> ~b, x: outer[~a]): outer[~b] := ?= x =>
    wrap_outer l r : wrap_outer (@: f l) (@ (abstract_map f) r)

abstract_map(f: ~a -> ~b): ~m[~a] -> ~m[~b] | functor ~m := @ &@: f

apply_again(f, x, count) :=
    ? (= count 0n) (@ f x) (apply_once f x (- count 1n))

apply_once(f, x, count) :=
    ? (= count 0n) (@ f x) (apply_again f x (- count 1n))

unpack(x: inner[z]): z := ?= x =>
    wrap_inner v : v

read(x: outer[z]): (z,z) := ?= x =>
    wrap_outer l r : (unpack l, unpack r)
"#,
    );
    fixture.accepts("", "((5, 9), (5, 9))\n");
}

#[test]
fn a_hidden_eager_root_value_dependency_is_rejected() {
    let fixture = Fixture::canonical(
        r#"box[~a] ::
    | boxed ~a

inc(x: z): z := + x 1z
seed : box[z] := @: &inc (boxed 9z)

functor box ::
    map := &map_box

map_box(f: ~a -> ~b, x: box[~a]): box[~b] := ?= x =>
    boxed v : boxed (helper (@ f v))

helper(x: ~a): ~a :=
    later := \u -> ?= seed =>
        boxed _ : x
    @ later ()

!^ =>
    ! print "cannot reach this effect"
"#,
    );
    for mode in ["check", "", "run-hir"] {
        let result = fixture.cli(mode, "");
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("cannot capture another root binding"),
            "{}: {}",
            mode,
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

const BOX_APPLICATIVE: &str = r#">> (box, reveal)

box[~a] ::
    | boxed ~a

functor box ::
    map := &mapper

applicative box ::
    pure := &inject
    apply := &apply_box

mapper(f: ~a -> ~b, x: box[~a]): box[~b] := ?= x =>
    boxed item : boxed (@ f item)

inject(x: ~a): box[~a] := boxed x

apply_box(f: box[~a -> ~b], x: box[~a]): box[~b] := ?= f =>
    boxed callback : ?= x =>
        boxed item : boxed (@ callback item)

reveal(x: box[~a]): ~a := ?= x =>
    boxed item : item
"#;

#[test]
fn nominal_applicative_dispatch_matches_direct_and_generic_references() {
    let fixture = Fixture::canonical(
        r#"<< "./box.flx" : left
<< "./box.flx" : right

increment(x: z): z := + x 1z
inj(x: ~a): ~m[~a] | applicative ~m := @1 x
ap(f: ~m[~a -> ~b], x: ~m[~a]): ~m[~b] | applicative ~m := @:: f x
abstract_ref/2 : ~m[~a -> ~b] -> ~m[~a] -> ~m[~b] | applicative ~m := &@::
pure_ref : z -> left.box[z] := &@1
apply_ref : left.box[z -> z] -> left.box[z] -> left.box[z] := &@::

from_pure : left.box[z] := @1 3z
method : left.box[z -> z] := inj &increment
from_app : left.box[z] := @:: method from_pure
from_ref := @ (@ apply_ref method) (@ pure_ref 9z)
from_generic := ap method (@1 7z)
from_generic_ref := abstract_ref method (@1 15z)

! =>
    ! print (left.reveal from_pure, right.reveal from_app, left.reveal from_ref, right.reveal from_generic, left.reveal from_generic_ref)
"#,
    );
    fixture.write("box.flx", BOX_APPLICATIVE);
    fixture.accepts("", "(3, 4, 10, 8, 16)\n");
}

#[test]
fn applicative_registration_requires_complete_local_methods_and_functor() {
    let absent_functor = BOX_APPLICATIVE.replace("functor box ::\n    map := &mapper\n", "");
    let absent_apply = BOX_APPLICATIVE.replace("    apply := &apply_box\n", "");
    let narrowed = BOX_APPLICATIVE.replace("inject(x: ~a): box[~a]", "inject(x: z): box[z]");
    for (source, hint) in [
        (absent_functor, "requires a Functor"),
        (absent_apply, "misses the apply method"),
        (narrowed, "pure needs an explicit unqualified signature"),
    ] {
        let fixture = Fixture::canonical(&source);
        let out = fixture.cli("check", "");
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(hint),
            "{:?}",
            out
        );
    }
}

#[test]
fn open_applicative_evidence_cannot_use_the_closed_ordered_kernel() {
    let source = r#"<< "./box.flx" : b
visit(f: ~a -> ~m[~b], xs: [~a]): ~m[[~b]] | traversal ~m := @>/ f xs
lift(x:z): b.box[z] := @1 x
bad := visit &lift [1z 2z]
"#;
    let fixture = Fixture::canonical(source);
    fixture.write("box.flx", BOX_APPLICATIVE);
    let out = fixture.cli("check", "");
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("does not satisfy traversal"),
        "{:?}",
        out
    );
}

const BOX_MONAD_METHOD: &str = r#"
monad box ::
    bind := &chain_box

chain_box(f: ~a -> box[~b], x: box[~a]): box[~b] := ?= x =>
    boxed item : @ f item
"#;

#[test]
fn nominal_monad_dispatch_supports_generic_bind_and_kleisli() {
    let source = r#"<< "./box.flx" : b
next(x:z): b.box[z] := @1 (+ x 1z)
twice : z -> b.box[z] := @>. &next &next
generic/2 : (~a -> ~m[~b]) -> ~m[~a] -> ~m[~b] | monad ~m := &@>>
ref : (z -> b.box[z]) -> b.box[z] -> b.box[z] := &@>>
start := b.boxed 4z
result1 := @>> &next start
result2 := @ (@ ref &next) start
result3 := generic &next start
result4 := @ twice 4z
! =>
    ! print (b.reveal result1, b.reveal result2, b.reveal result3, b.reveal result4)
"#;
    let fixture = Fixture::canonical(source);
    fixture.write("box.flx", &format!("{BOX_APPLICATIVE}{BOX_MONAD_METHOD}"));
    fixture.accepts("", "(5, 5, 5, 6)\n");
}

#[test]
fn nominal_monad_checks_prerequisite_and_own_rank_one_binding() {
    let absent = BOX_APPLICATIVE.replace(
        "applicative box ::\n    pure := &inject\n    apply := &apply_box\n",
        "",
    );
    let broken = BOX_MONAD_METHOD.replace(
        "chain_box(f: ~a -> box[~b], x: box[~a]): box[~b]",
        "chain_box(f: ~a -> box[~a], x: box[~a]): box[~a]",
    );
    for (source, hint) in [
        (
            format!("{absent}{BOX_MONAD_METHOD}"),
            "requires an Applicative",
        ),
        (
            format!("{BOX_APPLICATIVE}{broken}"),
            "bind needs an explicit unqualified signature",
        ),
    ] {
        let fixture = Fixture::canonical(&source);
        let out = fixture.cli("check", "");
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(hint),
            "{:?}",
            out
        );
    }
}

#[test]
fn owner_scoped_instances_dispatch_like_separate_registrations() {
    let library = format!("{BOX_APPLICATIVE}{BOX_MONAD_METHOD}")
        .replace("functor box ::\n    map := &mapper\n", "")
        .replace("applicative box ::\n    pure := &inject\n    apply := &apply_box\n", "")
        .replace(
            "monad box ::\n    bind := &chain_box\n",
            "instance box ::\n    @: := mapper\n    @1 := inject\n    @:: := apply_box\n    @>> := chain_box\n",
        );
    let fixture = Fixture::canonical(
        r#"<<"./box.flx" : left
<<"./box.flx" : right
inc(x:z):z := + x 1z
lift(x:z): left.box[z] := @1 (+ x 3z)
initial : left.box[z] := @1 8z
increment : right.box[z -> z] := @1 &inc
!^ =>
    ! print (right.reveal (@: &inc initial), left.reveal (@:: increment initial), right.reveal (@>> &lift initial))
"#,
    );
    fixture.write("box.flx", &library);
    fixture.accepts("", "(9, 9, 11)\n");

    let incomplete = library.replace("    @:: := apply_box\n", "");
    super::fixture::rejects_canonical(&incomplete, &["must supply both", "@1", "@::"]);
    let duplicate = library.replace("    @1 := inject\n", "    @1 := inject\n    @: := mapper\n");
    super::fixture::rejects_canonical(&duplicate, &["duplicate map method"]);
}

#[test]
fn inferred_contextual_qualifiers_are_checked_and_exported() {
    let library = r#">> (walk)
walk/2 : (~a -> ~m[~b]) -> ~t[~a] -> ~m[~t[~b]] | _ => @>/
"#;
    let fixture = Fixture::canonical(
        r#"<< "./generic.flx" : g
next(x:z):?z := ?1 (+ x 1z)
walked : ?[z] := g.walk &next [4z 7z]
!^ =>
    ! print walked
"#,
    );
    fixture.write("generic.flx", library);
    fixture.accepts("", "?1 [5 8]\n");

    let interface = flux_lang::interface_path(fixture.path().join("generic.flx"))
        .expect("checked interface retains the body's contextual requirements");
    let walk = interface
        .exports
        .iter()
        .find(|entry| entry.member.name == "walk")
        .unwrap();
    assert_eq!(
        walk.scheme
            .constraints
            .iter()
            .map(|constraint| constraint.class.to_string())
            .collect::<std::collections::BTreeSet<_>>(),
        ["traversable".to_owned(), "traversal".to_owned()]
            .into_iter()
            .collect()
    );

    super::fixture::rejects_canonical(
        "matches(x:~a, y:~a): b | _ := == x y\n",
        &["annotated signature lacks eq"],
    );
}
