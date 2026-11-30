//! Capability derivation depends on the representation, not on a type's name
//! or on samples of the variants that happen to occur in one input.
use super::hir_validation::checked;
use flux_lang::{
    diagnostic::Category,
    hir, hir_eval,
    semantic::{self, Mode, Policy},
    types::{Prim, Type},
};

fn reject(src: &str, reason: &str) {
    let p = crate::support::parse_historical(src).unwrap_or_else(|e| panic!("{src}: {e}"));
    let err = semantic::prepare(&p, Mode::Script, Policy::TypedOnly).unwrap_err();
    assert!(err.message.contains(reason), "{src}: {err}");
}

const COMMON: &str = r"
tree[~a] :: { | leaf ~a; | node tree[~a] tree[~a]; }
box[~a] :: { item:~a; }
badge[~a] :: { name:s; }
stamp[~a] :: { | ink; }
bucket(x:~a):~a | hash ~a := x
";

#[test]
fn derived_record_and_sum_keys_follow_structural_equality() {
    let p = checked(&format!(
        r#"{COMMON}
a:tree[d] := node (leaf 1.20d) (leaf 3.0d)
b:tree[d] := node (leaf 1.2d) (leaf 3.00d)
c:tree[d] := leaf 1.2d
x := box {{ item:=a }}
y := box {{ item:=b }}
one := .{{ a:=x; b:=0r }}
two := .{{ b:=-0r; a:=y }}
pf:badge[z->z] := badge {{ name:="hello" }}
ps:stamp[!z] := ink
g := =: . [one two]
h := =: . [a b c]
k := =: . [pf pf]
v := =: . [ps ps]
!^ =>
    ! print (== one two, == a c, # g, # h, # k, # v)
"#
    ));
    for optimize in [false, true] {
        let options = flux_lang::RuntimeOptions {
            optimize,
            ..Default::default()
        };
        assert_eq!(
            hir_eval::run_with_options(&p, options).unwrap().stdout,
            "(1b, 0b, 1, 2, 1, 1)\n"
        );
    }
}

#[test]
fn pending_obligations_reject_nested_noncapable_leaves_and_unknown_nominals() {
    for (decl, reason) in [
        (
            "fn0(x:z):z := x; a:=box {item:=&fn0;}; rejected:=bucket a;",
            "does not satisfy hash",
        ),
        (
            "fn0(x:z):z := x; a:=leaf &fn0; rejected:= == a a;",
            "does not satisfy eq",
        ),
        (
            "a:=box {item:= [1z 2z];}; rejected:= =: . [a];",
            "does not satisfy hash",
        ),
        (
            "fn0(x:z):z := x; a:= .{ v:=&fn0; }; rejected:=bucket a;",
            "does not satisfy hash",
        ),
        (
            "a:=box {item:=!{()};}; rejected := == a a;",
            "does not satisfy eq",
        ),
        (
            "a:=box {item:=3z;}; rejected := < a a;",
            "does not satisfy ord",
        ),
        (
            "fn0(x:z):z:=x; v:= &bucket; a:=box {item:=&fn0;}; rejected:= @ v a;",
            "does not satisfy hash",
        ),
    ] {
        reject(&format!("{COMMON}\n{decl}\n"), reason);
    }
}

#[test]
fn fixed_point_propagates_swapped_and_transformed_formals_without_unfolding() {
    const MUTUAL: &str = r"
aa[~x,~y] :: { | enter bb[~y,~x]; }
bb[~x,~y] :: { | takefirst ~x; | again aa[~y,~x]; }
tower[~x] :: { | base ~x; | step tower[[~x]]; }
f(x:z):z := x
";
    // aa's FIRST formal is phantom; bb's FIRST formal is live.
    let p=checked(&format!("{COMMON}\n{MUTUAL}\nx:aa[z->z,z] := enter (takefirst 1z)\ny:tower[z]:= step (base [3z])\n!^ =>\n    ! print (== x x, # (=: . [x x]), == y y)\n"));
    assert_eq!(hir_eval::run(&p).unwrap().stdout, "(1b, 1, 1b)\n");
    reject(
        &format!("{COMMON}\n{MUTUAL}\na:aa[z,z->z] := enter (takefirst &f)\nv:=bucket a\n"),
        "does not satisfy hash",
    );
    // Even 'base 1z' must be rejected for Hash: another possible variant
    // stores a sequence. Eq of the same nested recursion remains sound.
    reject(
        &format!("{COMMON}\n{MUTUAL}\na:tower[z] := base 1z\nv:=bucket a\n"),
        "does not satisfy hash",
    );
}

#[test]
fn forged_constructor_payload_is_rechecked_for_direct_and_first_class_capabilities() {
    for expr in [
        "out := == a a",
        "cmp:tree[z]->tree[z]->b := &==; out:= @@ cmp (a,a)",
    ] {
        let mut p = checked(&format!("{COMMON}\na:tree[z] := leaf 1z\n{expr}\n"));
        let leaf = p
            .constructors
            .values_mut()
            .find(|c| c.name.as_ref() == "leaf")
            .unwrap();
        leaf.payload[0] = Type::Action(Box::new(Type::Prim(Prim::Z)));
        let err = hir::validate(&p).unwrap_err();
        assert_eq!(err.structured().unwrap().category, Category::InvalidHir);
        assert!(err.message.contains("does not satisfy eq"), "{err}");
    }
}

#[test]
fn mutable_hir_cannot_drop_a_quantified_class_or_forge_its_instance() {
    let p = checked("same(x:~a,y:~a):b | eq ~a := == x y; checked := same 2z 3z;");
    let mut no_proof = p.clone();
    let decl = no_proof
        .groups
        .iter_mut()
        .flatten()
        .find(|d| !d.scheme.constraints.is_empty())
        .unwrap();
    decl.scheme.constraints.clear();
    assert!(hir::validate(&no_proof)
        .unwrap_err()
        .message
        .contains("declaration lacks eq"));
    let mut forged = p;
    let call = forged
        .arena
        .iter_mut()
        .find(|n| matches!(n.kind, hir::ExprKind::Call(hir::Target::Symbol(_), _)))
        .unwrap();
    let action = Type::Action(Box::new(Type::Prim(Prim::Unit)));
    call.callee_type = Some(Type::Fun(
        Box::new(action.clone()),
        Box::new(Type::Fun(Box::new(action), Box::new(Type::Prim(Prim::B)))),
    ));
    assert!(hir::validate(&forged)
        .unwrap_err()
        .message
        .contains("does not satisfy eq"));
}
