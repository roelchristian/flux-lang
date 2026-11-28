//! Explicit interfaces and independently checked exact operator relations.
use super::{hir_validation::checked, run_script, script};
use crate::support::flux;
use flux_lang::{
    hir::{self, CoreOp, ExprKind, Target},
    types::{Class, Prim, Type},
};
use std::fs;

const MODULE: &str = r#"
>> (mapping, transform, ratio)
mapping[~a,~b,~input,~output] ::
    run/2 : (~a -> ~b) -> ~input -> ~output
transform(w:mapping[~a,~b,~input,~output], f:~a -> ~b, x:~input):~output :=
    @@ (.run w) (f,x)
ratio/2 : ~a -> ~b -> q | exact ~a, exact ~b => / $1 $2
"#;

#[test]
fn same_interface_checks_distinct_container_and_result_types_across_modules() {
    let dir = script(
        "universalia-evidence",
        r#"<< "./interfaces.flx" : alg
seqmap:alg.mapping[z,z,[z],[z]] := alg.mapping { run := &@: }
optmap:alg.mapping[z,z,?z,?z] := alg.mapping { run := &@: }
counted(f:z->z, xs:[z]):n := # (@: f xs)
count:alg.mapping[z,z,[z],n] := alg.mapping { run := &counted }
doubled(x:z):z := + x x
!^ =>
    ! print (alg.transform seqmap &doubled [3z], alg.transform optmap &doubled (?1 9z), alg.transform count &doubled [7z 8z])
    ! print (@@ &alg.ratio (7n, 2d), alg.ratio 5z 2q)
"#,
    );
    fs::write(dir.path().join("interfaces.flx"), MODULE).unwrap();
    for optimize in ["0", "1"] {
        for args in [&[][..], &["run-hir"][..], &["check"][..]] {
            let output = flux()
                .current_dir(dir.path())
                .env("FLUX_OPTIMIZE", optimize)
                .args(args)
                .arg("test.flx")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                output.stdout,
                if args == ["check"] {
                    &b""[..]
                } else {
                    &b"([6], ?1 18, 2)\n(7/2, 5/2)\n"[..]
                }
            );
        }
    }
}

#[test]
fn constrained_interface_builders_and_competing_explicit_instances() {
    let dir = script(
        "universalia-selection",
        r#"
combine[~item,~out] ::
    run/1 : ~item -> ~out
plus(x:~a):combine[~a,~a] | exact ~a := combine { run := \y -> + x y }
times(x:~a):combine[~a,~a] | exact ~a := combine { run := \y -> * x y }
select(d:combine[~a,~b], x:~a):~b := @ (.run d) x
!^ =>
    ! print (select (plus 3z) 4z, select (times 3z) 4z)
"#,
    );
    let out = run_script(&dir, &["run-hir"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"(7, 12)\n");
}

#[test]
fn invalid_interface_arity_and_witness_result_fail_before_execution() {
    for (source, detail) in [
        (
            "shape[~a] ::\n    method/2 : ~a -> ~a\n",
            "at least 2 argument",
        ),
        ("shape[~a] ::\n    method/0 : ~a -> ~a\n", "from 1 to 64"),
        ("shape[~a] ::\n    method /1 : ~a -> ~a\n", "adjacent"),
        ("shape[~a] ::\n    method/1 : _ -> ~a\n", "complete type"),
        ("shape[~a] ::\n    method/\n", "arity"),
        (
            r#"<< "./interfaces.flx" : alg
wrong:alg.mapping[z,z,[z],?z] := alg.mapping { run := &@: }
"#,
            "cannot unify",
        ),
        (
            r#"<< "./interfaces.flx" : alg
mapping[~a,~b,~input,~output] ::
    run/2 : (~a -> ~b) -> ~input -> ~output
inc(x:z):z := + x 1z
d:mapping[z,z,[z],[z]] := mapping { run := &@: }
invalid := alg.transform d &inc [1z]
"#,
            "cannot unify",
        ),
        (
            r#"<< "./interfaces.flx" : alg
invalid := alg.ratio 1r 2z
"#,
            "does not satisfy exact",
        ),
    ] {
        let dir = script("universalia-bad-evidence", source);
        fs::write(dir.path().join("interfaces.flx"), MODULE).unwrap();
        let out = run_script(&dir, &["check"]);
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(detail),
            "{source}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn exact_division_generalizes_across_scalar_sequence_dense_and_first_class_calls() {
    let dir = script(
        "universalia-relations",
        r#"
ratio(a:~a,b:~b):q | exact ~a, exact ~b := / a b
vector(a:[~a],b:~b):[q] | exact ~a, exact ~b := / a b
dense(a:array[~a],b:~b):array[q] | exact ~a, exact ~b := / a b
indirect(a:~a,b:~b):q | exact ~a, exact ~b := @@ &/ (a,b)
relay(x,y) := ratio x y
!^ =>
    ! print (ratio 4n 5.25d, vector [4n 9n] 5z, dense (form [2n] [12z 21z]) 3n)
    ! print (indirect 3q 7n, relay 2d 9q, relay 4n 7d)
"#,
    );
    let out = run_script(&dir, &["run-hir"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.stdout,
        b"(16/21, [4/5 9/5], array [2] [4 7])\n(3/7, 2/9, 4/7)\n"
    );
}

#[test]
fn hir_admission_rechecks_exact_requirements_on_declarations_and_calls() {
    let p = checked(
        r#"
ratio(a:~a,b:~b):q | exact ~a, exact ~b := / a b
indirect(a:~a,b:~b):q | exact ~a, exact ~b := @@ &/ (a,b)
!^ =>
    ! print (ratio 4n 5d, indirect 4n 5d)
"#,
    );
    for reference in [false, true] {
        let mut forged = p.clone();
        let op = forged
            .arena
            .iter()
            .position(|n| {
                if reference {
                    matches!(n.kind, ExprKind::Reference(Target::Builtin(CoreOp::Div)))
                } else {
                    matches!(n.kind, ExprKind::Call(Target::Builtin(CoreOp::Div), _))
                }
            })
            .unwrap();
        let def = forged
            .groups
            .iter_mut()
            .flatten()
            .filter(|d| !d.formals.is_empty() && d.body.0 >= op)
            .min_by_key(|d| d.body.0)
            .unwrap();
        assert_eq!(
            def.scheme
                .constraints
                .iter()
                .filter(|c| c.class == Class::Exact)
                .count(),
            2
        );
        def.scheme.constraints.retain(|c| c.class != Class::Exact);
        assert!(hir::validate(&forged)
            .unwrap_err()
            .message
            .contains("lacks exact"));
    }

    let mut forged = p;
    let node = forged
        .arena
        .iter_mut()
        .find(|n| matches!(n.kind, ExprKind::Call(Target::Symbol(_), _)))
        .unwrap();
    let Some(Type::Fun(a, _)) = node.callee_type.as_mut() else {
        panic!("expected an instantiated checked call");
    };
    **a = Type::Prim(Prim::R);
    assert!(hir::validate(&forged)
        .unwrap_err()
        .message
        .contains("does not satisfy exact"));
}
