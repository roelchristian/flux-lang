use super::*;
use crate::{
    hir::{KernelFamily, NativeKernelSite},
    parser::parse,
    semantic::{prepare, Mode},
};

#[test]
fn ordinary_action_form_rejects_foreign_origin_window_finish_and_startup_tag() {
    let syntax = parse(
        r#"
!^ =>
    ! print (form [2n 1n] [2n 3n])
    ! print (form [1n 2n] [4n 5n])
"#,
    )
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = ExecutableModule::admit_actions(ir).unwrap().unwrap();
    let sites: Vec<_> = image
        .sites
        .iter()
        .enumerate()
        .filter_map(|(index, site)| match site.callee {
            Callee::Native(form) if form.operation == CoreOp::ArrayForm => Some((index, form)),
            _ => None,
        })
        .collect();
    let [(index, original), (_, sibling)] = sites.as_slice() else {
        panic!("expected two native form sites: {sites:?}");
    };
    let (index, original, sibling) = (*index, *original, *sibling);
    assert_eq!(original.family, KernelFamily::Dense);
    assert_ne!(original.origin, sibling.origin);
    let a = ir.kernel_call(original.origin).unwrap();
    let b = ir.kernel_call(sibling.origin).unwrap();
    assert_eq!(a.result(), b.result());
    assert!(a
        .operands()
        .iter()
        .zip(b.operands())
        .all(|(a, b)| ir.program().node(*a).ty == ir.program().node(*b).ty));
    assert!(NativeKernelSite::admit(ir, original.origin).is_none());
    assert!(image
        .post_operand_site(
            ir,
            Origin::Anonymous(original.origin),
            original.origin,
            false,
            None
        )
        .is_none());

    for bad in [
        sibling,
        NativeKernelSite {
            family: KernelFamily::StartupData,
            ..original
        },
    ] {
        image.sites[index].callee = Callee::Native(bad);
        assert!(verify::module(ir, &image).is_err(), "{bad:?}");
    }
    image.sites[index].callee = Callee::Native(original);
    let window = image.sites[index].operands;
    image.sites[index].operands.first.0 += 1;
    assert!(verify::module(ir, &image).is_err());
    image.sites[index].operands = window;

    let (at, dest) = image
        .code
        .iter()
        .enumerate()
        .find_map(|(at, instruction)| match instruction.op {
            Instruction::Call { dest, site, .. } if site.0 as usize == index => Some((at, dest)),
            _ => None,
        })
        .unwrap();
    assert_eq!(image.code[at + 1].op, Instruction::Finish(dest));
    image.code[at + 1].source = sibling.origin;
    assert!(verify::module(ir, &image).is_err());
    image.code[at + 1].source = original.origin;
    verify::module(ir, &image).unwrap();
}

#[test]
fn action_form_does_not_claim_the_reference_range_schedule() {
    let syntax = parse("!^ =>\n    ! print (form [2n] (.. 1n 2n))\n").unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let origin = ir
        .program()
        .arena
        .iter()
        .enumerate()
        .find_map(|(id, node)| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::ArrayForm), _)
            )
            .then_some(ExprId(id))
        })
        .unwrap();
    assert!(NativeKernelSite::admit_dense_form(ir, origin, false).is_none());
    assert!(NativeKernelSite::admit_initializer(ir, origin).is_none());
    assert!(ExecutableModule::admit_actions(ir).unwrap().is_none());
}

#[test]
fn preview_fixture_places_context_acceptance_before_the_ordinary_form_site() {
    let syntax = parse(include_str!(
        "../../../../tests/fixtures/embedding/action-form-preview.flx"
    ))
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = ExecutableModule::admit_actions(ir).unwrap().unwrap();
    verify::module(ir, &image).unwrap();
    let contextual = image
        .sites
        .iter()
        .position(|site| matches!(site.callee, Callee::Context(context) if context.op == CoreOp::ActionMap))
        .unwrap();
    let form = image
        .sites
        .iter()
        .position(|site| matches!(site.callee, Callee::Native(native) if native.operation == CoreOp::ArrayForm))
        .unwrap();
    assert!(contextual < form);
}
