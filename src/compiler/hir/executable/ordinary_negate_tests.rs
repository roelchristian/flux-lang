use super::*;
use crate::{
    hir::KernelFamily,
    parser::parse,
    semantic::{prepare, Mode},
};

#[test]
fn ordinary_real_unary_proof_is_source_bound_and_not_a_replay_site() {
    let syntax = parse(
        r#"
first(x:array[r]):array[r] := -: x
second(x:array[r]):array[r] := -: x
fork(a:array[r],b:array[r]):array[r] := + (-: a) b
! =>
    0n
"#,
    )
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = ExecutableModule::admit_actions(ir).unwrap().unwrap();
    let unary: Vec<_> = image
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
    let [(index, original), (_, sibling)] = unary.as_slice() else {
        panic!("expected two ordinary dense unary sites: {unary:?}");
    };
    let (index, original, sibling) = (*index, *original, *sibling);
    let a = ir.kernel_call(original.origin).unwrap();
    let b = ir.kernel_call(sibling.origin).unwrap();
    assert_eq!(a.result(), b.result());
    assert_ne!(original.origin, sibling.origin);
    assert_eq!(a.lift(), Some(LiftMode::LeftArray));

    // The original ready-fork child keeps its earlier proof and can still
    // supply the independently checked pre-operand ready entry.
    let fork = image
        .functions
        .iter()
        .enumerate()
        .find_map(|(index, function)| {
            image
                .ready_packed_entry(ir.program(), FunctionId(index as u32), function.start)
                .map(|_| function)
        })
        .expect("old ready-fork owner");
    assert!(image.code[fork.start.0 as usize..fork.end.0 as usize]
        .iter()
        .any(|op| match op.op {
            Instruction::Call { site, .. } => matches!(
                image.sites[site.0 as usize].callee,
                Callee::Native(native)
                    if native.family == KernelFamily::Dense && native.operation == CoreOp::Negate
            ),
            _ => false,
        }));
    let legacy_islands = ExecutableModule::admit_islands(ir).unwrap().unwrap();
    assert!(legacy_islands.sites.iter().all(|call| !matches!(
        call.callee, Callee::Native(native) if native.family == KernelFamily::OrdinaryDenseUnary
    )));

    let mut mutations = Vec::new();
    let authored = image.sites[index].clone();
    let mut forged = authored.clone();
    forged.callee = Callee::Native(sibling);
    mutations.push(forged);
    let mut forged = authored.clone();
    forged.callee = Callee::Native(crate::hir::NativeKernelSite {
        family: KernelFamily::Dense,
        ..original
    });
    mutations.push(forged);
    let mut forged = authored.clone();
    forged.callee = Callee::Native(crate::hir::NativeKernelSite {
        operation: CoreOp::Abs,
        ..original
    });
    mutations.push(forged);
    let mut forged = authored.clone();
    forged.operands.first.0 += 1;
    mutations.push(forged);
    let mut forged = authored.clone();
    forged.lift = Some(LiftMode::ArrayPair);
    mutations.push(forged);
    let mut forged = authored.clone();
    let Some(Operation::Numeric { result, .. }) = &mut forged.evidence else {
        panic!("ordinary negation has checked numeric evidence");
    };
    *result = Type::dense_array(Type::Prim(Prim::Z));
    mutations.push(forged);
    for bad in mutations {
        image.sites[index] = bad;
        assert!(
            verify::module(ir, &image).is_err(),
            "{:?}",
            image.sites[index]
        );
    }
    image.sites[index] = authored;
    verify::module(ir, &image).unwrap();
}

#[test]
fn ordinary_real_unary_proof_does_not_enlarge_other_lifts() {
    for definition in [
        "outside(x:array[z]):array[z] := -: x",
        "outside(x:array[r]):array[r] := | x",
        "outside(x:array[r]):array[r] := + x 1r",
    ] {
        let source = format!("{definition}\n! =>\n    0n\n");
        let syntax = parse(&source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        assert!(
            ExecutableModule::admit_actions(ir).unwrap().is_none(),
            "{source}"
        );
    }
}
