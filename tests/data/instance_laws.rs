//! Test observable laws without granting optimizer evidence to source instances.
use crate::support::{canonical_flux, configure_execution, TempDir};

fn assert_in_every_runtime(source: &str, expected: &str) {
    let fixture = TempDir::with_script("flux-instance-laws", "main.flx", source);
    fixture.write(
        "tree.flx",
        include_str!("../../examples/modules/traversal/tree.flx"),
    );
    fixture.write(
        "ordered.flx",
        include_str!("../../examples/modules/traversal/ordered.flx"),
    );
    for mode in [None, Some("run-hir")] {
        for generic in [false, true] {
            let mut command = canonical_flux();
            command
                .current_dir(fixture.path())
                .args(mode)
                .arg("main.flx");
            configure_execution(&mut command, generic, &[]);
            let out = command
                .output()
                .expect("execute nominal instance law fixture");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success() && stderr.is_empty(),
                "{mode:?} generic={generic}: {stderr}"
            );
            assert_eq!(
                out.stdout,
                expected.as_bytes(),
                "{mode:?} generic={generic}"
            );
        }
    }
}

#[test]
fn nominal_functor_identity_and_heterogeneous_composition_agree() {
    assert_in_every_runtime(
        r#"
box[~a] ::
    | boxed ~a

map_box(f:~a -> ~b, input:box[~a]):box[~b] := ?= input =>
    boxed x : boxed (@ f x)

functor box ::
    map := &map_box

unbox(input:box[~a]):~a := ?= input =>
    boxed x : x

lift(f:~a -> ~b):~m[~a] -> ~m[~b] | functor ~m := @ &@: f
id(x:~a):~a := x
text(x:z):s := $"v={x}"
size(x:s):n := # x
joined(x:z):n := size (text x)
seed := boxed -17z
witness : box[s] -> box[n] := lift &size

!^ =>
    ! print (unbox (@: &id seed), unbox seed)
    ! print (unbox (@: &joined seed), unbox (@ witness (@: &text seed)))
"#,
        "(-17, -17)\n(5, 5)\n",
    );
}

#[test]
fn nominal_applicative_and_monad_laws_hold_across_generic_dispatch() {
    assert_in_every_runtime(
        r#"
box[~a] ::
    | boxed ~a

map_box(f:~a -> ~b, input:box[~a]):box[~b] := ?= input =>
    boxed x : boxed (@ f x)

pure_box(x:~a):box[~a] := boxed x

apply_box(f:box[~a -> ~b], x:box[~a]):box[~b] := ?= f =>
    boxed call : ?= x =>
        boxed arg : boxed (@ call arg)

bind_box(f:~a -> box[~b], x:box[~a]):box[~b] := ?= x =>
    boxed arg : @ f arg

functor box ::
    map := &map_box

applicative box ::
    pure := &pure_box
    apply := &apply_box

monad box ::
    bind := &bind_box

unbox(x:box[~a]):~a := ?= x =>
    boxed item : item

unit(x:~a):~m[~a] | applicative ~m := @1 x
ap(f:~m[~a -> ~b], x:~m[~a]):~m[~b] | applicative ~m := @:: f x
chain(f:~a -> ~m[~b], x:~m[~a]):~m[~b] | monad ~m := @>> f x

id(x:z):z := x
inc(x:z):z := + x 1z
double(x:z):z := * x 2z
compose(f:z -> z, g:z -> z, x:z):z := @ f (@ g x)
at_five(f:z -> z):z := @ f 5z
first(x:z):box[z] := boxed (inc x)
second(x:z):box[z] := boxed (double x)
both(x:z):box[z] := chain &second (first x)

u : box[z -> z] := unit &inc
v : box[z -> z] := unit &double
w : box[z] := unit 5z
iid : box[z -> z] := unit &id
cmp : box[(z -> z) -> (z -> z) -> z -> z] := unit &compose
five : box[(z -> z) -> z] := unit &at_five
six : box[z] := unit 6z

!^ =>
    ! print (== (unbox (ap iid w)) (unbox w), == (unbox (ap u w)) (unbox six))
    ! print (== (unbox (ap (ap (ap cmp u) v) w)) (unbox (ap u (ap v w))), == (unbox (ap u w)) (unbox (ap five u)))
    ! print (== (unbox (chain &first w)) (unbox (first 5z)), == (unbox (chain &pure_box w)) (unbox w))
    ! print (== (unbox (chain &second (chain &first w))) (unbox (chain &both w)))
"#,
        "(1b, 1b)\n(1b, 1b)\n(1b, 1b)\n1b\n",
    );
}

#[test]
fn nominal_traversal_agrees_with_mapping_folding_and_optional_to_result() {
    assert_in_every_runtime(
        r#"
<< "./tree.flx" : t

id(x:z):?z := ?1 x
inc(x:z):z := + x 1z
visit_inc(x:z):?z := ?1 (inc x)
select(x:z):?z := ? (> x 0z) (?1 (inc x)) ?0
success(x:~a):~a^s := ^1 x
to_result(x:?~a):~a^s := ?? (^0 "absent") (@: &success x)
select_result(x:z):z^s := to_result (select x)
render(seed:s, x:z):s := $"{seed}{x},"
ordered(x:t.tree[z]):s := /: &render "" x
positive := t.node (t.leaf 2z) (t.node (t.leaf 5z) (t.leaf 7z))
missing := t.node (t.leaf 2z) (t.leaf -5z)
identity : ?t.tree[z] := @>/ &id positive
mapped : ?t.tree[z] := @>/ &visit_inc positive
kept : t.tree[z]^s := to_result (@>/ &select positive)
kept_natural : t.tree[z]^s := @>/ &select_result positive
absent : t.tree[z]^s := to_result (@>/ &select missing)
absent_natural : t.tree[z]^s := @>/ &select_result missing

!^ =>
    ! print (== (ordered (?! identity)) (ordered positive), == (ordered (?! mapped)) (ordered (@: &inc positive)))
    ! print (== (@: &ordered kept) (@: &ordered kept_natural), == (/: &+ 0z (?! mapped)) 17z)
    ! print (== (@: &ordered absent) (@: &ordered absent_natural))
"#,
        "(1b, 1b)\n(1b, 1b)\n1b\n",
    );
}
