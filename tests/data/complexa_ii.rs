use super::specialised_arrays::{equivalent_canonical as equivalent, Outcome};

#[test]
fn complexa_ii_matches_an_authored_hermitian_fold_and_matrix_composition() {
    equivalent(
        include_str!("../../examples/mathematics/hermitian-products.flx"),
        Outcome::Ok("ok (cx(-2, -1), 1b, 1b, 1b)\n"),
        &[],
    );
}

#[test]
fn complexa_ii_adjoint_keeps_signed_zero_and_the_principal_branch_cut() {
    equivalent(
        r#"
<< cx
<< arr

a := form [2n 3n] [
    cx.make 0r 7r cx.make -4r 0r cx.make -4r -0.0r
    cx.make 0r 9r cx.make -1r -0.0r cx.make -1r 0r
]
offset := arr.sect [1n 2n] [2n 2n] a

answer := ^ =>
    adj := ^? cx.adjoint offset
    recopy := form [4n] (|: adj)
    (dim adj, ,. cx.im adj, ,. cx.im recopy, ,. cx.im (cx.sqrt adj))

!^ =>
    ! print answer
"#,
        Outcome::Ok("ok ([2 2], [-0 0 0 -0], [-0 0 0 -0], [-2 1 2 -1])\n"),
        &[],
    );
}

#[test]
fn complexa_ii_keeps_badshape_recoverable_and_checks_each_rounded_term() {
    equivalent(
        r#"
<< cx

e: [cx] := []
v := form [1n] [cx.make 1e308r 0r]
m := form [1n 1n] v
u := form [1n] [cx.make 2r 0r]
twice := form [1n 1n] u
left := form [1n 0n] e
right := form [0n 2n] e
empty := form [0n] e

!^ =>
    ! print (cx.dot m v, cx.dot empty v, cx.mul left twice, cx.adjoint v)
    ! print (cx.dot v u, cx.mul m twice, cx.dot empty empty)
    ! print (cx.mul left right, cx.adjoint left)
"#,
        Outcome::Ok(concat!(
            "(err badshape, err badshape, err badshape, err badshape)\n",
            "(err nonfinite, err nonfinite, ok cx(0, 0))\n",
            "(ok array [1 2] [cx(0, 0) cx(0, 0)], ok array [0 1] [])\n",
        )),
        &[],
    );
}

#[test]
fn complexa_ii_does_not_shadow_other_bare_error_constructors() {
    equivalent(
        r#"
<< cx
<< stat

caught(e: staterr): b := ?= e =>
    badshape : 1b
    _ : 0b

!^ =>
    ! print (caught stat.badshape)
"#,
        Outcome::Ok("1b\n"),
        &[],
    );
}

#[test]
fn complexa_ii_does_not_admit_ordering_implicit_promotion_or_scalar_lifting() {
    use flux_lang::{
        parser::parse,
        semantic::{prepare, Mode},
    };
    let setup = r#"
<< cx
complex := cx.make 1r 2r
array := form [1n] [complex]
real := form [1n] [1r]
"#;
    for rejected in [
        "out := < complex complex",
        "out := cx.dot array real",
        "out := cx.dot [array] [array]",
        "out := cx.adjoint complex",
    ] {
        let source = format!("{setup}{rejected}\n");
        let parsed = parse(&source).unwrap();
        assert!(prepare(&parsed, Mode::Script).is_err(), "{rejected}");
    }
}

#[test]
fn complexa_ii_first_class_signature_is_checked_by_hir_admission() {
    use flux_lang::{
        hir::{self, CoreOp, ExprKind, Target},
        parser::parse,
        semantic::{prepare, Mode},
        types::{Prim, Type},
    };
    let source = r#"
<< cx
<< lin

a := form [1n] [cx.make 2r -3r]
inner : array[cx] -> array[cx] -> cx^linerr := &cx.dot
same := @ (@ inner a) a
forward := cx.dot a a
"#;
    let parsed = parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let mut forged = prepared.hir().clone();
    let call = forged
        .arena
        .iter_mut()
        .find(|node| matches!(node.kind, ExprKind::Call(Target::Builtin(CoreOp::CxDot), _)))
        .expect("checked complex contraction");
    call.ty = Type::Prim(Prim::R);
    let error = hir::validate(&forged).unwrap_err();
    assert!(error.message.contains("cx.dot"), "{error:?}");
}

#[test]
fn complexa_ii_packed_outputs_use_less_tracked_payload_at_equal_work() {
    use super::script::Script;
    use crate::support::configure_execution;

    let fixture = Script::canonical(
        "flux-complexa-ii",
        "test.flx",
        include_str!("../../tests/fixtures/numerical/complex-empty-matmul.flx"),
    );
    let profile = |generic| {
        let mut command = fixture.command(Some("profile"));
        configure_execution(&mut command, generic, &[]);
        let process = command.output().expect("run complex resource profile");
        assert!(process.status.success(), "{process:?}");
        assert_eq!(process.stdout, b"ok ([128 128], ?1 cx(0, -0))\n");
        let stderr = String::from_utf8(process.stderr).unwrap();
        let metric = |name| {
            stderr
                .lines()
                .filter_map(|line| line.split_once('\t'))
                .find_map(|(key, value)| (name == key).then(|| value.parse::<usize>().unwrap()))
                .unwrap_or_else(|| panic!("missing {name}: {stderr}"))
        };
        (metric("work_units"), metric("tracked_peak_bytes"))
    };
    let packed = profile(false);
    let generic = profile(true);
    assert_eq!(packed.0, generic.0);
    assert!(packed.1 < generic.1, "{packed:?} >= {generic:?}");
}
