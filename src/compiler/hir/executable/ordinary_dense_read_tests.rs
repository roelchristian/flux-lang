use super::*;
use crate::{
    hir::{KernelFamily, NativeKernelSite},
    parser::parse,
    semantic::{prepare, Mode},
};

const SOURCE: &str = include_str!("../../../../benchmarks/nucleus_iii/action-dense-read.flx");

#[test]
fn action_dense_reads_verify_exact_origin_operation_and_register_window() {
    let syntax = parse(SOURCE).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    assert!(ir
        .program()
        .groups
        .iter()
        .flatten()
        .all(|d| !d.formals.is_empty()));
    let mut image = ExecutableModule::admit_actions(ir).unwrap().unwrap();
    let reads: Vec<_> = image
        .sites
        .iter()
        .enumerate()
        .filter_map(|(index, site)| match site.callee {
            Callee::Native(native) if native.family == KernelFamily::OrdinaryDenseUnary => {
                Some((index, native))
            }
            _ => None,
        })
        .collect();
    let &[(shape_at, shape), (_, flatten)] = reads.as_slice() else {
        panic!("expected exact shape and flatten sites: {reads:?}");
    };
    assert_eq!(shape.operation, CoreOp::ArrayShape);
    assert_eq!(flatten.operation, CoreOp::Flatten);
    for read in [shape, flatten] {
        assert_eq!(
            NativeKernelSite::admit_action_dense_read(ir, read.origin),
            Some(read)
        );
        assert!(NativeKernelSite::admit(ir, read.origin).is_none());
        assert!(NativeKernelSite::admit_initializer(ir, read.origin).is_none());
    }
    let authored = image.sites[shape_at].clone();
    for forged in [
        NativeKernelSite {
            origin: flatten.origin,
            ..shape
        },
        NativeKernelSite {
            family: KernelFamily::Dense,
            ..shape
        },
        NativeKernelSite {
            operation: CoreOp::ArrayRavel,
            ..shape
        },
    ] {
        image.sites[shape_at].callee = Callee::Native(forged);
        assert!(verify::module(ir, &image).is_err());
    }
    image.sites[shape_at] = authored.clone();
    image.sites[shape_at].operands.first.0 += 1;
    assert!(verify::module(ir, &image).is_err());
    image.sites[shape_at] = authored;
    verify::module(ir, &image).unwrap();
}

#[test]
fn action_dense_reads_do_not_admit_sequence_flatten_or_non_action_owners() {
    for source in [
        "!^ =>\n    ! print (,. [[1z 2z] [3z]])\n",
        "extent(x:array[z]):[n] := dim x\n! =>\n    0n\n",
    ] {
        let syntax = parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        assert!(ExecutableModule::admit_actions(prepared.execution_ir())
            .unwrap()
            .is_none());
    }
}
