//! A partial image can be useful to Preview without owning eager demand.
use super::*;
use crate::hir::executable::{
    seeded_graph::SeededGraph, verify, CallId, CallWitness, Callee, CapturedTarget, EvidenceSite,
    Instruction, ShapeSite,
};
use crate::{
    hir::{CoreOp, KernelFamily, NativeKernelSite},
    parser, semantic,
};

const SOURCE: &str =
    include_str!("../../../../../tests/fixtures/consummatio/preview-stream-demand.flx");

fn program(source: &str) -> HirProgram {
    let syntax = parser::parse(source).unwrap();
    semantic::prepare(&syntax, semantic::Mode::Script)
        .unwrap()
        .hir()
        .clone()
}

#[test]
fn startup_claim_rejects_transitive_legacy_demand_without_erasing_partial_bodies() {
    let source = program(SOURCE);
    let ir = ExecutionIr::admit(&source).unwrap();
    let image = ExecutableModule::admit_islands(ir).unwrap().unwrap();
    verify::module(ir, &image).unwrap();
    assert!(image.sites.iter().any(|site| matches!(site.callee,
        Callee::Native(kernel) if kernel.operation == CoreOp::StreamCollect)));
    assert!(VerifiedStartup::claim(ir, &image).unwrap().is_none());
    // An unused bridge is not reached merely because it occupies the same
    // physical image. Pure eager startup can still publish its own value.
    let source =
        program("<< stream\ndrain(input:stream[z]):[z] := stream.collect input\nsaved := 7z\n");
    let ir = ExecutionIr::admit(&source).unwrap();
    let image = ExecutableModule::admit_islands(ir).unwrap().unwrap();
    assert!(image.sites.iter().any(|site| matches!(site.callee,
        Callee::Native(kernel) if kernel.operation == CoreOp::StreamCollect)));
    assert!(VerifiedStartup::claim(ir, &image).unwrap().is_some());
}

#[test]
fn startup_call_graph_is_instruction_bound_and_rejects_invalid_indices_and_spoofed_pools() {
    let source = program(SOURCE);
    let ir = ExecutionIr::admit(&source).unwrap();
    let image = ExecutableModule::admit_islands(ir).unwrap().unwrap();
    let mut changed = ExecutableModule::admit_islands(ir).unwrap().unwrap();
    changed.complete_callables = true;
    assert!(VerifiedStartup::claim(ir, &changed).unwrap().is_none());
    assert!(verify::module(ir, &changed).is_err());

    let index = image
        .sites
        .iter()
        .position(|site| {
            matches!(site.callee,
        Callee::Native(kernel) if kernel.operation == CoreOp::StreamCollect)
        })
        .unwrap();
    let mut changed = ExecutableModule::admit_islands(ir).unwrap().unwrap();
    let Callee::Native(mut kernel) = changed.sites[index].callee else {
        unreachable!()
    };
    kernel.family = KernelFamily::Leaf;
    changed.sites[index].callee = Callee::Native(kernel);
    assert!(VerifiedStartup::claim(ir, &changed).unwrap().is_none());
    assert!(verify::module(ir, &changed).is_err());
    kernel.operation = CoreOp::StreamTake;
    kernel.family = KernelFamily::DeferredConstructor;
    changed.sites[index].callee = Callee::Native(kernel);
    assert!(
        verify::module(ir, &changed).is_err(),
        "pool metadata cannot replace the checked source operation"
    );

    let mut changed = ExecutableModule::admit_islands(ir).unwrap().unwrap();
    let call = changed
        .code
        .iter_mut()
        .find(|instruction| {
            matches!(instruction.op,
        Instruction::Call { site, .. } if site.0 as usize == index)
        })
        .unwrap();
    let Instruction::Call { site, .. } = &mut call.op else {
        unreachable!()
    };
    *site = CallId(u32::MAX);
    assert!(SeededGraph::from_image(&changed).is_none());
    assert!(VerifiedStartup::claim(ir, &changed).is_err());

    let mut changed = ExecutableModule::admit_islands(ir).unwrap().unwrap();
    let direct = changed
        .sites
        .iter_mut()
        .find(|site| site.callee.direct_function().is_some())
        .unwrap();
    direct.callee = Callee::Direct(FunctionId(u32::MAX));
    assert!(SeededGraph::from_image(&changed).is_none());
    assert!(VerifiedStartup::claim(ir, &changed).is_err());
    let mut changed = ExecutableModule::admit_islands(ir).unwrap().unwrap();
    changed.functions[0].end.0 = u32::MAX;
    assert!(SeededGraph::from_image(&changed).is_none());
    assert!(VerifiedStartup::claim(ir, &changed).is_err());

    let mut changed = image;
    changed.sites.push(changed.sites[index].clone());
    assert!(VerifiedStartup::claim(ir, &changed).unwrap().is_none());
    assert!(
        verify::module(ir, &changed).is_err(),
        "unused pool entries cannot change ownership"
    );
}

#[test]
fn startup_call_graph_closes_cycles_shaped_calls_and_unknown_dynamic_targets() {
    let mut graph = SeededGraph::new(8);
    graph.observe(0, Callee::Direct(FunctionId(1)));
    graph.observe(
        1,
        Callee::Shaped(ShapeSite {
            target: FunctionId(2),
            origin: ExprId(0),
            body: ExprId(0),
            returns_shape: true,
        }),
    );
    graph.observe(2, Callee::Direct(FunctionId(1)));
    graph.observe(
        2,
        Callee::Native(NativeKernelSite {
            origin: ExprId(0),
            operation: CoreOp::QueryMaterialize,
            family: KernelFamily::Query,
        }),
    );
    graph.observe(3, Callee::Indirect);
    graph.observe(
        4,
        Callee::CapturedChoice([
            CapturedTarget {
                function: FunctionId(1),
                bound: 0,
            },
            CapturedTarget {
                function: FunctionId(6),
                bound: 0,
            },
        ]),
    );
    graph.observe(
        5,
        Callee::WithEvidence(EvidenceSite {
            function: FunctionId(1),
            body: ExprId(0),
            head: 0,
            witness: CallWitness::Sequence,
        }),
    );
    graph.observe(
        7,
        Callee::CapturedIndirect {
            function: FunctionId(5),
            bound: 1,
        },
    );
    assert_eq!(
        graph.owners_reaching_legacy_demand().collect::<Vec<_>>(),
        [true, true, true, true, true, true, false, true]
    );
    let mut graph = SeededGraph::new(2);
    graph.observe(0, Callee::Indirect);
    assert_eq!(
        graph.owners_reaching_legacy_demand().collect::<Vec<_>>(),
        [false, false]
    );
}
