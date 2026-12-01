//! Conditional source evidence for kinded nominal constructors.
use super::fixture::{rejects_canonical, Fixture};

const LIB: &str = r#"
>> (box, wrap, unwrap)

box[~g/1, ~a] ::
    value : ~g[~a]

wrap(x: ~g[~a]): box[~g, ~a] := box =>
    value := x

unwrap(x: box[~g, ~a]): ~g[~a] := .value x

map_box(f: ~a -> ~b, x: box[~g, ~a]): box[~g, ~b] | _ :=
    wrap (@: f (unwrap x))

pure_box(x: ~a): box[~g, ~a] | _ := wrap (@1 x)

ap_box(f: box[~g, ~a -> ~b], x: box[~g, ~a]): box[~g, ~b] | applicative ~g :=
    wrap (@:: (unwrap f) (unwrap x))

bind_box(f: ~a -> box[~g, ~b], x: box[~g, ~a]): box[~g, ~b] | monad ~g :=
    wrap (@>> (\ item -> unwrap (@ f item)) (unwrap x))

fold_box(f: ~b -> ~a -> ~b, seed: ~b, x: box[~g, ~a]): ~b | foldable ~g :=
    /: f seed (unwrap x)

traverse_box(f: ~a -> ~e[~b], x: box[~g, ~a]): ~e[box[~g, ~b]] | traversable ~g, traversal ~e :=
    @: wrap (@>/ f (unwrap x))

instance box[2] ::
    @: := map_box
    @1 := pure_box
    @:: := ap_box
    @>> := bind_box
    /: := fold_box
    @>/ := traverse_box
"#;

#[test]
fn kinded_roles_support_direct_referenced_generic_and_structural_calls() {
    let fixture = Fixture::canonical(
        r#"
<< "./lib.flx" : one
<< "./lib.flx" : same
inc(x: z): z := + x 1z
next(x: z): one.box[?_, z] := @1 (inc x)
present(x: z): ?z := ?1 (inc x)
generic(f: ~a -> ~m[~b], x: ~m[~a]): ~m[~b] | monad ~m := @>> f x
generic_fold(f: ~b -> ~a -> ~b, seed: ~b, x: ~m[~a]): ~b | foldable ~m :=
    /: f seed x
generic_visit(f: ~a -> ~m[~b], x: ~t[~a]): ~m[~t[~b]] | traversable ~t, traversal ~m :=
    @>/ f x

v : one.box[?_, z] := @1 3z
mf : same.box[?_, z -> z] := @1 &inc
ref : one.box[?_, z -> z] -> one.box[?_, z] -> one.box[?_, z] := &@::
part := @ ref mf
mapped := @: inc v
applied := @ part v
bound := generic &next applied
visited : ?(same.box[?_, z]) := generic_visit &present v
collected : ?(same.box[?_, z]) := @// (one.wrap (?1 (?1 9z)))

!^ =>
    ! print (one.unwrap mapped, same.unwrap applied, one.unwrap bound)
    ! print (/: + 1z v, generic_fold &+ 2z v, one.unwrap (?! visited), same.unwrap (?! collected))
"#,
    );
    fixture.write("lib.flx", LIB);
    fixture.accepts("", "(?1 4, ?1 4, ?1 5)\n(4, 5, ?1 4, ?1 9)\n");
}

#[test]
fn inferred_fixed_head_requirements_propagate_through_later_methods() {
    let fixture = Fixture::canonical(
        r#"
<< "./lib.flx" : lib
>> (outer, map_outer)

outer[~g/1, ~a] ::
    value : lib.box[~g, ~a]

wrap(x: lib.box[~g, ~a]): outer[~g, ~a] := outer =>
    value := x

map_outer(f: ~a -> ~b, x: outer[~g, ~a]): outer[~g, ~b] | _ :=
    wrap (@: f (.value x))

functor outer[2] ::
    map := &map_outer

inc(x: z): z := + x 1z
source : outer[?_, z] := wrap (@1 4z)
result := @: inc source

!^ =>
    ! print (lib.unwrap (.value result))
"#,
    );
    fixture.write("lib.flx", LIB);
    fixture.accepts("", "?1 5\n");
    let iface = flux_lang::interface_path(fixture.path().join("main.flx")).unwrap();
    let method = iface
        .exports
        .iter()
        .find(|entry| entry.member.name == "map_outer")
        .unwrap();
    assert_eq!(method.scheme.constraints.len(), 1);
    assert_eq!(method.scheme.constraints[0].class.to_string(), "functor");
}

#[test]
fn generic_class_requires_all_roles_but_a_direct_role_does_not() {
    let declarations = r#"
bare[~a] ::
    | unadmitted ~a

mark[~g/1, ~a] ::
    | plain ~a
    | tagged ~a ~g[()]

map_mark(f: ~a -> ~b, x: mark[~g, ~a]): mark[~g, ~b] := ?= x =>
    plain value : plain (@ f value)
    tagged value witness : tagged (@ f value) witness

pure_mark(x: ~a): mark[~g, ~a] := plain x
ap_mark(f: mark[~g, ~a -> ~b], x: mark[~g, ~a]): mark[~g, ~b] | applicative ~g := ?= f =>
    plain callback : map_mark callback x
    tagged callback witness : map_mark callback x

instance mark[2] ::
    @: := map_mark
    @1 := pure_mark
    @:: := ap_mark

inc(x: z): z := + x 1z
sample := tagged 4z (unadmitted ())
callback := tagged &inc (unadmitted ())

direct(hint: mark[~g, z]): mark[~g, z] := @1 4z
read(x: mark[~g, z]): z := ?= x =>
    plain value : value
    tagged value witness : value
"#;
    Fixture::canonical(&format!(
        "{declarations}\n!^ =>\n    ! print (read (direct sample))\n"
    ))
    .accepts("", "4\n");
    rejects_canonical(
        &format!(
            "{declarations}\nthrough(f: ~m[~a -> ~b], x: ~m[~a]): ~m[~b] | applicative ~m := @:: f x\nbad := through callback sample\n"
        ),
        &["fixed constructor", "does not satisfy applicative"],
    );
    rejects_canonical(
        &format!("{declarations}\nbad := @:: callback sample\n"),
        &["fixed constructor", "does not satisfy applicative"],
    );
}

#[test]
fn repeated_nominal_owner_is_not_a_constructor_evidence_cycle() {
    let fixture = Fixture::canonical(
        r#"
<< "./lib.flx" : lib
inc(x: z): z := + x 1z
generic(f: ~a -> ~b, x: ~m[~a]): ~m[~b] | functor ~m := @: f x
inject_like(hint: ~g[~a], value: ~a): ~g[~a] | applicative ~g := @1 value
nested := lib.wrap (lib.wrap (?1 3z))
value := inject_like nested 7z
mapped := generic &inc value
!^ =>
    ! print (lib.unwrap (lib.unwrap mapped))
"#,
    );
    fixture.write("lib.flx", LIB);
    fixture.accepts("", "?1 8\n");
}

#[test]
fn inferred_traversal_publishes_independent_ordered_effect_even_for_a_map_only_body() {
    let fixture = Fixture::canonical(
        r#"
>> (cell, visit_cell)
cell[~fixed/1, ~a] ::
    | contained ~a

map_cell(f: ~a -> ~b, x: cell[~fixed, ~a]): cell[~fixed, ~b] := ?= x =>
    contained item : contained (@ f item)

fold_cell(f: ~b -> ~a -> ~b, seed: ~b, x: cell[~fixed, ~a]): ~b := ?= x =>
    contained item : @ (@ f seed) item

visit_cell(f: ~a -> ~e[~b], x: cell[~fixed, ~a]): ~e[cell[~fixed, ~b]] | _ := ?= x =>
    contained item : @: contained (@ f item)

instance cell[2] ::
    @: := map_cell
    /: := fold_cell
    @>/ := visit_cell

source : cell[?_, z] := contained 4z
next(x: z): ?z := ?1 (+ x 1z)
result : ?(cell[?_, z]) := @>/ next source

!^ =>
    ! print (/: + 1z (?! result))
"#,
    );
    fixture.accepts("", "6\n");
    let iface = flux_lang::interface_path(fixture.path().join("main.flx")).unwrap();
    let method = iface
        .exports
        .iter()
        .find(|entry| entry.member.name == "visit_cell")
        .unwrap();
    assert_eq!(method.scheme.constraints.len(), 1);
    assert_eq!(method.scheme.constraints[0].class.to_string(), "traversal");
}
