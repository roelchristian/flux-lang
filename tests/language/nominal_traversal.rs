//! Dispatch of source-defined structural instances through checked evidence.
use super::fixture::Fixture;

const BOX: &str = r#">> (box)
box[~a] ::
    | boxed ~a

mapbox(f: ~a -> ~b, x: box[~a]): box[~b] := ?= x =>
    boxed value : boxed (@ f value)

foldbox(f: ~b -> ~a -> ~b, seed: ~b, x: box[~a]): ~b := ?= x =>
    boxed value : @ (@ f seed) value

visitbox(f: ~a -> ~m[~b], x: box[~a]): ~m[box[~b]] | traversal ~m := ?= x =>
    boxed value : @: &boxed (@ f value)

functor box ::
    map := &mapbox

foldable box ::
    fold := &foldbox

traversable box ::
    traverse := &visitbox
"#;

#[test]
fn structural_dispatch_for_visible_and_abstract_source_heads() {
    let source = r#"<< "./box.flx" : x
<< "./box.flx" : same
<< "act"

visit(f: ~a -> ~m[~b], x: ~t[~a]): ~m[~t[~b]] | traversable ~t, traversal ~m :=
    @>/ f x
gather(x: ~t[~m[~a]]): ~m[~t[~a]] | traversable ~t, traversal ~m :=
    @// x
fold(f: ~b -> ~a -> ~b, seed: ~b, x: ~t[~a]): ~b | foldable ~t :=
    /: f seed x
add(acc: z, x: z): z := + acc x
half(x: z): ?q := ?1 (/ x 2z)
reject(x: z): ?z := ?0
action(x: z): !z := act.pure (+ x 3z)
unbox(x: x.box[~a]): ~a := ?= x =>
    x.boxed y : y

one : x.box[z] := same.boxed 8z
reference : (z -> z -> z) -> z -> x.box[z] -> z := &/:
visitref : (z -> ?q) -> x.box[z] -> ?(x.box[q]) := &@>/
forward : ?(x.box[q]) := visit &half one
reified : ?(x.box[q]) := @ (@ visitref &half) one
absent : ?(x.box[z]) := @>/ &reject one
collected : ?(x.box[z]) := @// (x.boxed (?1 13z))
gathered : ?(x.box[z]) := gather (x.boxed (?1 15z))
collect_ref : x.box[?z] -> ?(x.box[z]) := &@//
gather_ref : ?(x.box[z]) := @ collect_ref (x.boxed (?1 17z))
plan : !(x.box[z]) := visit &action one

!^ =>
    ! print (/: &add 2z one, fold &add 4z one, @ (@ (@ reference &add) 8z) one)
    ! print (unbox (?! forward), unbox (?! reified), ?+ absent)
    ! print (unbox (?! collected), unbox (?! gathered), unbox (?! gather_ref))
    ! print (unbox (! plan), unbox (! plan))
"#;
    let fixture = Fixture::canonical(source);
    fixture.write("box.flx", BOX);
    fixture.accepts("", "(10, 12, 16)\n(4, 4, 0b)\n(13, 15, 17)\n(11, 11)\n");
}

#[test]
fn applicative_is_not_ordered_traversal_effect_evidence() {
    let source = r#"unsafe(f: z -> ~m[z], x: [z]): ~m[[z]] | applicative ~m := @>/ f x
"#;
    let out = Fixture::canonical(source).cli("check", "");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("lacks traversal"));
}

#[test]
fn fixed_parameter_source_folds_and_traversals_keep_its_other_arguments() {
    let source = r#"
tagged[~tag, ~a] ::
    | marked ~tag ~a

tally[~meta, ~a] ::
    | counted ~meta ~a

map(f: ~a -> ~b, x: tagged[~tag, ~a]): tagged[~tag, ~b] := ?= x =>
    marked tag value : marked tag (@ f value)
fold(f: ~b -> ~a -> ~b, seed: ~b, x: tagged[~tag, ~a]): ~b := ?= x =>
    marked tag value : @ (@ f seed) value
visit(f: ~a -> ~m[~b], x: tagged[~tag, ~a]): ~m[tagged[~tag, ~b]] | traversal ~m := ?= x =>
    marked tag value : @: (@ &marked tag) (@ f value)
tally_fold(f: ~b -> ~a -> ~b, seed: ~b, x: tally[~meta, ~a]): ~b := ?= x =>
    counted meta value : @ (@ f seed) value

functor tagged[2] ::
    map := &map
foldable tagged ::
    fold := &fold
traversable tagged ::
    traverse := &visit
foldable tally[2] ::
    fold := &tally_fold

fold_gen(f: ~b -> ~a -> ~b, seed: ~b, x: ~t[~a]): ~b | foldable ~t := /: f seed x
visit_gen(f: ~a -> ~m[~b], x: ~t[~a]): ~m[~t[~b]] | traversable ~t, traversal ~m := @>/ f x

ratio(x: z): ?q := ?1 (/ x 2z)
tag_display(x: tagged[s, q]): (s, q) := ?= x =>
    marked tag value : (tag, value)
one : tagged[s, z] := marked "tag" 8z
direct : ?(tagged[s, q]) := @>/ &ratio one
indirect : ?(tagged[s, q]) := visit_gen &ratio one
collected : ?(tagged[s, q]) := @// (marked "keep" (?1 6q))

!^ =>
    ! print (/: &+ 1z one, fold_gen &+ 2z (counted "not a functor" 8z))
    ! print (tag_display (?! direct), tag_display (?! indirect), tag_display (?! collected))
"#;
    Fixture::canonical(source).accepts("", "(9, 10)\n((tag, 4), (tag, 4), (keep, 6))\n");
}

#[test]
fn registered_tree_defers_action_callbacks_and_stops_on_absence() {
    let source = r#"<< "./tree.flx" : t
<< "act"

missing(v: z): ?z := ? (= v 1z) ?0 (?1 (// v 0z))
build(v: z): !z := act.pure (// v 0z)
observe(v: z): !z := ! =>
    message := ! print v
    + v 3z

tree : t.tree[z] := t.node (t.leaf 1z) (t.leaf 2z)
absent : ?(t.tree[z]) := @>/ &missing tree
unused : !(t.tree[z]) := @>/ &build tree
deferred : !(t.tree[z]) := @>/ &observe tree

!^ =>
    ! print (?+ absent)
    ! print "ready"
    ! print (/: &+ 0z (! deferred))
    ! print (/: &+ 0z (! deferred))
"#;
    let fixture = Fixture::canonical(source);
    fixture.write(
        "tree.flx",
        include_str!("../../examples/modules/traversal/tree.flx"),
    );
    fixture.write(
        "ordered.flx",
        include_str!("../../examples/modules/traversal/ordered.flx"),
    );
    fixture.accepts("", "0b\nready\n1\n2\n9\n1\n2\n9\n");
}

const COUNTED_CODEC: &str = include_str!("../../examples/modules/traversal/ordered.flx");

#[test]
fn checked_rebuild_rejects_mismatched_length_before_invocation_and_requires_exact_count() {
    let program = r#"<< "./ordered.flx" : ordered

rebuild(values: [z]): ([z], n) := (values, REPORT)
checked : [z] := ordered.checked_rebuild &rebuild 2n VALUES

!^ =>
    ! print checked
"#;
    let fixture = Fixture::canonical(
        &program
            .replace("REPORT", "# values")
            .replace("VALUES", "[3z 4z]"),
    );
    fixture.write("ordered.flx", COUNTED_CODEC);
    fixture.accepts("", "[3 4]\n");

    for (report, values) in [
        ("1n", "[3z 4z]"),
        ("3n", "[3z 4z]"),
        ("// (# values) 0n", "[3z]"),
        ("// (# values) 0n", "[3z 4z 5z]"),
    ] {
        let fixture =
            Fixture::canonical(&program.replace("REPORT", report).replace("VALUES", values));
        fixture.write("ordered.flx", COUNTED_CODEC);
        for mode in ["run-hir", ""] {
            let result = fixture.cli(mode, "");
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(!result.status.success() && result.stdout.is_empty());
            assert!(stderr.contains("cannot unwrap ?0"), "{mode}: {stderr}");
            assert!(!stderr.contains("division"), "{mode}: {stderr}");
        }
    }
}

#[test]
fn counted_traversal_keeps_native_stop_suspension_and_empty_product() {
    let source = r#"<< "./ordered.flx" : ordered
<< "actopt"

crate[~a] ::
    | packed [~a]

items(x: crate[~a]): [~a] := ?= x =>
    packed values : values

restore(original: crate[~a], values: [~b]): (crate[~b], n) :=
    (packed values, # values)
poison(original: crate[~a], values: [~b]): (crate[~b], n) := ?! ?0
missing(x: z): ?z := ? (= x 1z) ?0 (?1 (// x 0z))
alternatives(x: z): [z] := [x (+ x 10z)]
trace(x: z): !z := ! =>
    line := ! print x
    + x 3z

stop_on_first(x: z): actopt[z] := actopt.wrap (! =>
    line := ! print x
    ? (= x 1z) ?0 (?1 (// x 0z)))

source : crate[z] := packed [1z 2z]
stopped : ?crate[z] := ordered.traverse &missing &items &poison source
empty : crate[z] := packed []
products : [crate[z]] := ordered.traverse &alternatives &items &restore empty
deferred : !crate[z] := ordered.traverse &trace &items &restore source
stop_action : actopt[crate[z]] := ordered.traverse &stop_on_first &items &poison source

!^ =>
    ! print "action pending"
    ! print (! (actopt.unwrap stop_action))
    ! print (?+ stopped)
    ! print (@: &items products)
    ! print "ready"
    ! print (items (! deferred))
    ! print (items (! deferred))
"#;
    let fixture = Fixture::canonical(source);
    fixture.write("ordered.flx", COUNTED_CODEC);
    fixture.accepts(
        "",
        "action pending\n1\n?0\n0b\n[[]]\nready\n1\n2\n[4 5]\n1\n2\n[4 5]\n",
    );
}
