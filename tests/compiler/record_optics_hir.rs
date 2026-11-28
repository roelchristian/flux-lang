use super::hir_validation::checked;
use flux_lang::{
    hir::{self, CoreOp, ExprKind, Target},
    types::{Prim, Type},
};

#[test]
fn forged_selector_focus_and_update_evidence_is_rejected_at_admission() {
    let p = checked(
        r#"
<< "rec"
x := .{ b := 4z; c := 2q }
p:lens[.{b:z;c:q},z] := rec.path &.b
v := rec.set p 5z x
"#,
    );
    let mut forged = p.clone();
    let node = forged
        .arena
        .iter_mut()
        .find(|n| matches!(n.kind, ExprKind::Call(Target::Builtin(CoreOp::RecPath), _)))
        .unwrap();
    node.kind = ExprKind::Literal(hir::Literal::Unit);
    assert!(hir::validate(&forged)
        .unwrap_err()
        .message
        .contains("opaque lens"));
    let mut wrong = p.clone();
    let node = wrong
        .arena
        .iter_mut()
        .find(|n| matches!(n.kind, ExprKind::Reference(Target::Projection(_))))
        .unwrap();
    node.kind = ExprKind::Reference(Target::Projection("c".into()));
    assert!(hir::validate(&wrong)
        .unwrap_err()
        .message
        .contains("row or lens"));
    let mut wrong = p.clone();
    let node = wrong
        .arena
        .iter_mut()
        .find(|n| matches!(n.kind, ExprKind::Call(Target::Builtin(CoreOp::RecPath), _)))
        .unwrap();
    let Type::Applied(_, args) = &mut node.ty else {
        panic!("lens application")
    };
    args[1] = Type::Prim(Prim::B);
    assert!(hir::validate(&wrong)
        .unwrap_err()
        .message
        .contains("row or lens"));
    let mut wrong = p.clone();
    let node = wrong
        .arena
        .iter_mut()
        .find(|n| matches!(n.kind, ExprKind::Call(Target::Builtin(CoreOp::RecSet), _)))
        .unwrap();
    node.ty = Type::Prim(Prim::B);
    assert!(hir::validate(&wrong)
        .unwrap_err()
        .message
        .contains("row or lens"));
}

#[test]
fn exported_path_retains_its_applied_nominal_root() {
    let main = r#"
<< "model.flx" : m
<< "rec"
s:m.sample[z] := m.sample { val := 3z }
!^ =>
    ! print rec.get m.field (rec.set m.field 9z s)
"#;
    let module = r#"
<< "rec" : r
>> (sample, field)
sample[~a] ::
    val : ~a
field:lens[sample[z],z] := r.path &.val
"#;
    let tree = super::script("record-lens-module", main);
    std::fs::write(tree.join("model.flx"), module).unwrap();
    let run = super::run_script(&tree, &["run-hir"]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"9\n");

    std::fs::write(
        tree.join("model.flx"),
        module.replace("(sample, field)", "(field)"),
    )
    .unwrap();
    let out = crate::support::flux()
        .current_dir(tree.path())
        .args(["interface", "model.flx"])
        .output()
        .unwrap();
    assert!(
        !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("private nominal type")
    );
}
