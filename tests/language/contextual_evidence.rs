//! Static evidence selection for the closed Monas III constructor capabilities.
use super::fixture::{rejects_canonical, Fixture};
use flux_lang::{hir, parser, semantic, types::Class};

#[test]
fn closed_builtin_outputs_inside_a_polymorphic_scope() {
    Fixture::canonical(
        r#"
<< "act"

inc(x: z): z := + x 1z
make(x: ~a): (~a, ?z, !z) :=
    (x, @: &inc (?1 2z), act.map &inc (act.pure 3z))
checked := make "payload"

!^ =>
    ! print (.1 checked, .2 checked, ! (.3 checked))
"#,
    )
    .accepts("", "(payload, ?1 3, 4)\n");
}

#[test]
fn one_tacit_definition_maps_and_binds_all_builtin_instances() {
    Fixture::canonical(
        r#"
<< "act"

through/2 : (~a -> ~b) -> ~m[~a] -> ~m[~b] | functor ~m => @:
follow/2 : (~a -> ~m[~b]) -> ~m[~a] -> ~m[~b] | monad ~m => @>>
injected(x: ~a): ~m[~a] | applicative ~m := @1 x
wrapped_apply(f: ~m[~a -> ~b], x: ~m[~a]): ~m[~b] | applicative ~m := @:: f x
delegate(f: ~a -> ~b, x: ~m[~a]): ~m[~b] | monad ~m := through f x
unit_then_map(x: ~a, f: ~a -> ~b): ~m[~b] | applicative ~m := through f (injected x)
doubled(x:z):z := * x 2z
try_again(x:z):?z := ? (> x 1z) (?1 x) ?0
try_later(x:z):z^s := ^1 (+ x 1z)
returned(x:z):!z := act.pure (+ x 1z)
negative : z^s := ^0 "stop"
success : z^s := ^1 5z
some_fun : ?(z -> z) := injected &doubled
value_ref : (z -> z) -> [z] -> [z] := &through
action_value : !z := injected 5z
from_result : z^s := unit_then_map 4z &doubled
from_action : !z := unit_then_map 6z &doubled
from_scope : ?z := delegate &doubled (?1 2z)

!^ =>
    ! print (through &doubled (?1 3z), through &doubled negative, @ (@ value_ref &doubled) [1z 2z])
    ! print (follow &try_again (?1 1z), follow &try_later success, wrapped_apply some_fun (?1 5z))
    ! print (from_result, ! from_action, from_scope)
    ! print (! (through &doubled action_value), ! (follow &returned action_value))
"#,
    )
    .accepts(
        "",
        "(?1 6, err stop, [2 4])
(?0, ok 6, ?1 10)
(ok 8, 12, ?1 4)
(10, 6)
",
    );
}

#[test]
fn ordered_generic_traversal_uses_context_kernels_and_preserves_suspension() {
    let fixture = Fixture::canonical(
        r#"
collect(xs: [~m[~a]]): ~m[[~a]] | applicative ~m := @// xs
visit(f: ~a -> ~m[~b], xs: [~a]): ~m[[~b]] | applicative ~m := @>/ f xs
select(x:z):?z := ? (= x 0z) ?0 (?1 (// 10z 0z))
branch(x:z):[z] := ? (= x 0z) [] [x (// 10z (+ x 1z))]
observe(x:z):!z := ! =>
    printed := ! print x
    + x 1z
optional : ?[z] := visit &select [0z 1z]
seq : [[z]] := visit &branch [3z 0z -1z]
empty_seq : [[z]] := collect []
action : ![z] := visit &observe [4z 5z]
choices : [[z]] := collect [[1z 2z] [3z 4z]]

!^ =>
    ! print (optional, seq, empty_seq, choices)
    ! print (! action)
"#,
    );
    fixture.accepts(
        "",
        "(?0, [], [[]], [[1 3] [1 4] [2 3] [2 4]])
4
5
[5 6]
",
    );
}

#[test]
fn generic_effects_preserve_independent_optional_and_result_source_shapes() {
    Fixture::canonical(
        r#"
collect_optional(x: ?(~m[~a])): ~m[?~a] | applicative ~m := @// x
visit_result(f: ~a -> ~m[~b], x: ~a^~e): ~m[~b^~e] | applicative ~m := @>/ f x
spread(x:z):[z] := [x (+ x 1z)]
failure : z^s := ^0 "missing"
sample : z^s := ^1 4z
normal : [z^s] := visit_result &spread sample
skipped : [z^s] := visit_result &spread failure
alternatives : [?z] := collect_optional (?1 [3z 7z])
absent : ?[z] := ?0
kept : [?z] := collect_optional absent

!^ =>
    ! print (normal, skipped, alternatives, kept)
"#,
    )
    .accepts("", "([ok 4 ok 5], [err missing], [?1 3 ?1 7], [?0])\n");
}

#[test]
fn contextual_evidence_survives_module_aliases_and_curried_boundary() {
    let fixture = Fixture::canonical(
        r#"
<< "effects.flx" : generic

increment(x:z):z := + x 1z
positive(x:z):?z := ? (> x 0z) (?1 x) ?0
double(x:z):?z := ?1 (* x 2z)
mapper : [z] -> [z] := generic.mapper &increment
composer : (z -> ?z) -> (z -> ?z) -> z -> ?z := &generic.chain
callable : z -> ?z := @@ composer (&double, &positive)

!^ =>
    ! print (@ mapper [3z 5z], @ callable 3z, @ callable 0z)
"#,
    );
    fixture.write(
        "effects.flx",
        r#"
>> (mapper, chain)

mapper(f: ~a -> ~b): (~m[~a] -> ~m[~b]) | functor ~m := @ &@: f
chain/2 : (~b -> ~m[~c]) -> (~a -> ~m[~b]) -> (~a -> ~m[~c]) | monad ~m := &@>.
"#,
    );
    fixture.accepts("", "([4 6], ?1 6, ?0)\n");
}

#[test]
fn missing_or_insufficient_evidence_is_a_static_error() {
    rejects_canonical(
        "bad(x: ~m[z]): ~m[z] := @: &. x
",
        &["lacks", "functor", "~m"],
    );
    rejects_canonical(
        "bad(f: z -> ~m[z], x: ~m[z]): ~m[z] | applicative ~m := @>> f x
",
        &["lacks", "monad"],
    );
    rejects_canonical(
        "bad(x: ~a): ~a | functor ~a := x
",
        &["expects a unary constructor variable"],
    );
    rejects_canonical(
        concat!(
            "box[~a] ::\n    | boxed ~a\n",
            "through(f: ~a -> ~b, x: ~m[~a]): ~m[~b] | functor ~m := @: f x\n",
            "bad := through &. (boxed 1z)\n",
        ),
        &["does not satisfy functor"],
    );
}

#[test]
fn hir_independently_checks_contextual_operation_scope_and_identity() {
    let source = "map(f: ~a -> ~b, x: ~m[~a]): ~m[~b] | functor ~m := @: f x\n";
    let parsed = parser::parse_with_syntax(source, parser::SyntaxPolicy::Canonical).unwrap();
    let prepared = semantic::prepare(&parsed, semantic::Mode::Script, semantic::Policy::TypedOnly)
        .expect("typed HIR");
    let program = prepared.hir().unwrap();
    hir::validate(program).unwrap();

    let mut missing = program.clone();
    let def = missing.groups.iter_mut().flatten().next().unwrap();
    assert_eq!(def.scheme.constraints[0].class, Class::Functor);
    def.scheme.constraints.clear();
    assert!(hir::validate(&missing).is_err());

    let mut forged = program.clone();
    let target = forged
        .arena
        .iter_mut()
        .find_map(|node| match &mut node.kind {
            hir::ExprKind::Call(hir::Target::Contextual(_, head), _) => Some(head),
            _ => None,
        })
        .unwrap();
    *target = u32::MAX;
    assert!(hir::validate(&forged).is_err());
}

#[test]
fn closed_structural_evidence_supports_independent_source_and_effect_constructors() {
    Fixture::canonical(
        r#"
walk/2 : (~a -> ~m[~b]) -> ~t[~a] -> ~m[~t[~b]] | traversable ~t, applicative ~m := &@>/
gather(x: ~t[~m[~a]]): ~m[~t[~a]] | traversable ~t, applicative ~m :=
    @// x
gather_same(x: ~t[~t[~a]]): ~t[~t[~a]] | traversable ~t, applicative ~t :=
    @// x
fold/3 : (~b -> ~a -> ~b) -> ~b -> ~t[~a] -> ~b | foldable ~t := &/:
choices(x:z):[z] := [x (+ x 1z)]
skip(x:z):?z := ?1 (// x 0z)
success : z^s := ^1 4z
failure : z^s := ^0 "source"
walked : [z^s] := walk &choices success
kept_err : ?(z^s) := walk &skip failure
absent_optional : ?z := ?0
kept_absent : ?(?z) := walk &skip absent_optional
collected : [?z] := gather (?1 [3z 7z])
both : [[z]] := gather_same [[1z 2z] [3z 4z]]

!^ =>
    ! print (walked, kept_err, kept_absent, collected, both)
    ! print (fold &- 10z [2z 3z], fold &- 10z (?1 2z), fold &- 10z failure)
"#,
    )
    .accepts(
        "",
        "([ok 4 ok 5], ?1 err source, ?1 ?0, [?1 3 ?1 7], [[1 3] [1 4] [2 3] [2 4]])
(5, 8, 10)
",
    );
}

#[test]
fn structural_capabilities_are_not_inferred_from_effect_or_value() {
    rejects_canonical(
        "bad(f: z -> ?z, x: ~t[z]): ?(~t[z]) | monad ~t := @>/ f x
",
        &["lacks", "traversable"],
    );
    rejects_canonical(
        concat!(
            "<< \"act\"\n",
            "walk(f: ~a -> ?~b, x: ~t[~a]): ?(~t[~b]) | traversable ~t := @>/ f x\n",
            "callback(x:z):?z := ?1 x\n",
            "bad := walk &callback (act.pure 1z)\n",
        ),
        &["does not satisfy traversable"],
    );
    rejects_canonical(
        "bad(f: z -> z -> z, x: ~t[z]): z | functor ~t := /: f 0z x
",
        &["lacks", "foldable"],
    );
}

#[test]
fn hir_real_context_cannot_supply_a_forged_structural_witness() {
    let source = "collect(f: z -> ?z, x: ~t[z]): ?(~t[z]) | traversable ~t := @>/ f x\n";
    let parsed = parser::parse_with_syntax(source, parser::SyntaxPolicy::Canonical).unwrap();
    let prepared = semantic::prepare(&parsed, semantic::Mode::Script, semantic::Policy::TypedOnly)
        .expect("typed HIR");
    let program = prepared.hir().unwrap();
    hir::validate(program).unwrap();

    let mut forged = program.clone();
    let def = forged.groups.iter_mut().flatten().next().unwrap();
    assert_eq!(def.scheme.constraints[0].class, Class::Traversable);
    def.scheme.constraints[0].class = Class::Monad;
    assert!(hir::validate(&forged).is_err());
}

#[test]
fn generic_source_witness_preserves_the_nominal_action_effect_policy() {
    Fixture::canonical(
        r#"
<< "actres"
<< "actopt"

walk/2 : (~a -> ~m[~b]) -> ~t[~a] -> ~m[~t[~b]] | traversable ~t, applicative ~m := &@>/
gather(x: ~t[~m[~a]]): ~m[~t[~a]] | traversable ~t, applicative ~m := @// x
fallible(x:z):actres[s,z] :=
    result : z^s := ? (= x 0z) (^0 "stop") (^1 (// 10z (+ x 1z)))
    actres.from_result result
maybe(x:z):actopt[z] :=
    actopt.from_optional (? (= x 0z) ?0 (?1 (// 10z (+ x 1z))))
never(x:z):actres[s,z] := actres.pure (// x 0z)
source_failure : z^s := ^0 "source"
unchanged : actres[s,z^s] := walk &never source_failure
stopped : actres[s,[z]] := walk &fallible [2z 0z -1z]
absent : actopt[[z]] := walk &maybe [2z 0z -1z]
sample : ?actres[s,z] := ?1 (actres.pure 8z)
nested : actres[s,?z] := gather sample

!^ =>
    ! print (! (actres.unwrap unchanged), ! (actres.unwrap stopped))
    ! print (! (actopt.unwrap absent), ! (actres.unwrap nested))
"#,
    )
    .accepts("", "(ok err source, err stop)\n(?0, ok ?1 8)\n");
}
