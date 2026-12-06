use super::*;
use crate::{
    hir::{KernelFamily, NativeKernelSite},
    parser::parse,
    semantic::{prepare, Mode},
};

const SOURCE: &str = include_str!("../../../../tests/fixtures/embedding/action-dense-read.flx");

#[test]
fn complete_startup_verifies_dense_views_alongside_a_numeric_recipe() {
    let syntax = parse(include_str!(
        "../../../../tests/fixtures/consummatio/lifted-pointwise.flx"
    ))
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    assert!(matches!(
        image.startup_claim,
        startup::StartupClaim::ClosedData(_)
    ));
    assert!(verify::module(ir, &image).is_err());
    assert!(image.functions.iter().enumerate().any(|(index, function)| {
        (function.start.0..function.end.0).any(|pc| {
            image
                .packed_range_form(ir, FunctionId(index as u32), Pc(pc))
                .is_some_and(|proof| proof.startup)
        })
    }));
    let call = image
        .sites
        .iter_mut()
        .find(|site| {
            matches!(site.callee, Callee::Native(native)
            if native.operation == CoreOp::ArraySection && native.family == KernelFamily::Dense)
        })
        .unwrap();
    let Callee::Native(native) = &mut call.callee else {
        unreachable!();
    };
    native.operation = CoreOp::Transpose;
    assert!(verify::module_with_closed_data(ir, &image).is_err());
}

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
            NativeKernelSite::admit_dense_read(ir, read.origin, false),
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
fn action_dense_read_certificates_do_not_claim_generic_leaf_overloads() {
    let mut generic_overloads = 0;
    for source in [
        "!^ =>\n    ! print (,. [[1z 2z] [3z]])\n",
        "!^ =>\n    ! print (+/ [1r 2r])\n",
        "!^ =>\n    ! print (+/ (form [2n] [1z 2z]))\n",
        "extent(x:array[z]):[n] := dim x\n! =>\n    0n\n",
        "total(x:array[r]):array[r] := +/ x\n!^ =>\n    ! print (total (form [1n] [4r]))\n",
    ] {
        let syntax = parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        if let Some(mut image) = ExecutableModule::admit_actions(ir).unwrap() {
            verify::module(ir, &image).unwrap();
            // A generic leaf can own a pure overload without acquiring the
            // narrower dense-unary certificate. Forging its family must fail.
            for slot in 0..image.sites.len() {
                let Callee::Native(leaf) = image.sites[slot].callee else {
                    continue;
                };
                assert_ne!(leaf.family, KernelFamily::OrdinaryDenseUnary, "{source}");
                if leaf.family == KernelFamily::Leaf {
                    generic_overloads += 1;
                    image.sites[slot].callee = Callee::Native(NativeKernelSite {
                        family: KernelFamily::OrdinaryDenseUnary,
                        ..leaf
                    });
                    assert!(verify::module(ir, &image).is_err(), "{source}");
                    image.sites[slot].callee = Callee::Native(leaf);
                }
            }
            verify::module(ir, &image).unwrap();
        }
    }
    assert!(
        generic_overloads > 0,
        "generic leaves must own the newly supported overloads"
    );
}

#[test]
fn action_real_sum_verifies_its_ordinary_owner_and_exact_operand_window() {
    let syntax = parse("!^ =>\n    ! print (+/ (form [2n] [1r 2r]))\n").unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = ExecutableModule::admit_actions(ir).unwrap().unwrap();
    let at = image
        .sites
        .iter()
        .position(|site| {
            matches!(site.callee, Callee::Native(native)
            if native.operation == CoreOp::Sum && native.family == KernelFamily::OrdinaryDenseUnary)
        })
        .unwrap();
    let authored = image.sites[at].clone();
    let Callee::Native(sum) = authored.callee else {
        unreachable!();
    };
    assert!(NativeKernelSite::admit(ir, sum.origin).is_none());
    assert!(NativeKernelSite::admit_initializer(ir, sum.origin)
        .is_some_and(|site| site.origin == sum.origin
            && site.operation == sum.operation
            && site.family == KernelFamily::Leaf));
    image.sites[at].callee = Callee::Native(NativeKernelSite {
        operation: CoreOp::ArraySumAxis,
        ..sum
    });
    assert!(verify::module(ir, &image).is_err());
    image.sites[at] = authored.clone();
    image.sites[at].operands.first.0 += 1;
    assert!(verify::module(ir, &image).is_err());
    image.sites[at] = authored;
    verify::module(ir, &image).unwrap();
}

const EXACT_ROOT_READ: &str =
    include_str!("../../../../tests/fixtures/embedding/action-exact-root-read.flx");

#[test]
fn exact_root_reads_verify_owner_overload_and_authored_operands() {
    let syntax = parse(EXACT_ROOT_READ).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = ExecutableModule::admit_actions(ir).unwrap().unwrap();
    let native_sites: Vec<_> = image
        .sites
        .iter()
        .enumerate()
        .filter_map(|(at, site)| match site.callee {
            Callee::Native(native) => Some((at, native)),
            _ => None,
        })
        .collect();
    for (op, count) in [(CoreOp::Lookup, 8), (CoreOp::EqualWhole, 3)] {
        assert_eq!(
            native_sites
                .iter()
                .filter(|(_, native)| native.operation == op
                    && native.family == KernelFamily::ExactRootRead)
                .count(),
            count
        );
    }
    let &(slot, original) = native_sites
        .iter()
        .find(|(_, native)| native.operation == CoreOp::Lookup)
        .unwrap();
    let &(_, other_lookup) = native_sites
        .iter()
        .filter(|(_, native)| native.operation == CoreOp::Lookup)
        .nth(1)
        .unwrap();
    let first = ir.kernel_call(original.origin).unwrap();
    let second = ir.kernel_call(other_lookup.origin).unwrap();
    assert_ne!(original.origin, other_lookup.origin);
    assert_eq!(first.result(), second.result());
    assert!(first
        .operands()
        .iter()
        .zip(second.operands())
        .all(|(a, b)| ir.program().node(*a).ty == ir.program().node(*b).ty));
    assert_eq!(
        NativeKernelSite::admit_exact_root_read(ir, original.origin),
        Some(original)
    );
    assert!(NativeKernelSite::admit(ir, original.origin).is_none());
    assert!(
        NativeKernelSite::admit_initializer(ir, original.origin)
            .is_some_and(|site| site.origin == original.origin
                && site.operation == original.operation
                && site.family == KernelFamily::Leaf)
    );
    // A generic kernel certificate owns its source and operands, independently
    // of a caller. The instruction verifier separately validates that caller's
    // origin, lexical environment and exact operand window below.
    assert!(image
        .post_operand_site(
            ir,
            Origin::Anonymous(original.origin),
            original.origin,
            false,
            None
        )
        .is_some_and(|site| site.origin == original.origin && site.family == KernelFamily::Leaf));

    let authored = image.sites[slot].clone();
    for substituted in [
        other_lookup,
        NativeKernelSite {
            operation: CoreOp::EqualWhole,
            ..original
        },
        NativeKernelSite {
            family: KernelFamily::ClosedOptional,
            ..original
        },
    ] {
        image.sites[slot].callee = Callee::Native(substituted);
        assert!(verify::module(ir, &image).is_err());
    }
    image.sites[slot] = authored.clone();
    image.sites[slot].operands.first.0 += 1;
    assert!(verify::module(ir, &image).is_err());
    image.sites[slot] = authored;

    let mut shape_owners = 0;
    for function in &image.functions {
        let owner @ Origin::Named { .. } = function.origin else {
            continue;
        };
        let body = owner.definition(ir.program()).unwrap().body;
        assert_eq!(
            named_formal_shape(ir, owner, body).map(|site| site.operation),
            Some(CoreOp::ArrayShape)
        );
        assert!(named_formal_shape(ir, owner, original.origin).is_none());
        shape_owners += 1;
    }
    assert_eq!(shape_owners, 2);
    verify::module(ir, &image).unwrap();
}

#[test]
fn exact_root_read_certificates_do_not_claim_generic_leaf_overloads() {
    let mut generic_overloads = 0;
    for source in [
        "!^ =>\n    ! print (== [1z] [1z])\n",
        "!^ =>\n    ! print (.: 1n [4r])\n",
        "!^ =>\n    ! print (.: [1n] (form [1n] [4z]))\n",
        "shape(a:array[r]):[n] := dim (|: a)\n!^ =>\n    ! print (shape (form [1n] [4r]))\n",
        "lookup(a:array[r]):?r := .: [1n] a\n!^ =>\n    ! print (lookup (form [1n] [4r]))\n",
    ] {
        let syntax = parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        if let Some(mut image) = ExecutableModule::admit_actions(ir).unwrap() {
            verify::module(ir, &image).unwrap();
            for slot in 0..image.sites.len() {
                let Callee::Native(leaf) = image.sites[slot].callee else {
                    continue;
                };
                assert_ne!(leaf.family, KernelFamily::ExactRootRead, "{source}");
                if leaf.family == KernelFamily::Leaf {
                    generic_overloads += 1;
                    // The kernel signature can satisfy both certificates;
                    // the owner-specific instruction proof still determines
                    // which one is legal at this site.
                    image.sites[slot].callee = Callee::Native(NativeKernelSite {
                        family: KernelFamily::ExactRootRead,
                        ..leaf
                    });
                    assert!(verify::module(ir, &image).is_err(), "{source}");
                    image.sites[slot].callee = Callee::Native(leaf);
                }
            }
            verify::module(ir, &image).unwrap();
        }
    }
    assert!(
        generic_overloads > 0,
        "generic structural equality must remain executable"
    );
}
