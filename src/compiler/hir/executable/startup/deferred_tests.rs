//! Constructor certificates cannot be reused as terminal/callback ownership.
use super::super::{verify, Callee, ExecutableModule};
use crate::{
    hir::{CoreOp, KernelFamily, NativeKernelSite},
    semantic::{prepare, Mode},
};

#[test]
fn deferred_constructor_certificates_reject_forged_source_operation_and_family() {
    let source =
        "<< stream\nfirst := stream.range 1n 3n\nsecond := stream.range 2n 4n\n! =>\n    0n\n";
    let syntax = crate::parser::parse(source).unwrap();
    let ready = prepare(&syntax, Mode::Script).unwrap();
    let ir = ready.execution_ir();
    let mut image = ExecutableModule::admit_islands(ir).unwrap().unwrap();
    verify::module(ir, &image).unwrap();
    let constructors: Vec<_> = image
        .sites
        .iter()
        .enumerate()
        .filter_map(|(slot, site)| match site.callee {
            Callee::Native(kernel) if kernel.family == KernelFamily::DeferredConstructor => {
                Some((slot, kernel))
            }
            _ => None,
        })
        .collect();
    let &[(slot, original), (_, foreign)] = constructors.as_slice() else {
        panic!("expected two independently bound range constructors")
    };
    assert_eq!(original.operation, foreign.operation);
    assert_ne!(original.origin, foreign.origin);
    for forged in [
        NativeKernelSite {
            family: KernelFamily::Leaf,
            ..original
        },
        NativeKernelSite {
            operation: CoreOp::StreamCollect,
            ..original
        },
        NativeKernelSite {
            origin: foreign.origin,
            ..original
        },
    ] {
        image.sites[slot].callee = Callee::Native(forged);
        assert!(verify::module(ir, &image).is_err());
    }
    image.sites[slot].callee = Callee::Native(original);
    let call = image.sites[slot].clone();
    image.sites[slot].operands.first.0 += 1;
    assert!(verify::module(ir, &image).is_err());
    image.sites[slot] = call;
    verify::module(ir, &image).unwrap();
}
