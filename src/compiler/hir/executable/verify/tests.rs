use super::*;
use crate::semantic::{prepare, Mode};

fn check_return_boundary(
    source: &str,
    lower: fn(ExecutionIr<'_>) -> Option<ExecutableModule>,
    select: impl FnOnce(&ExecutableModule) -> (usize, Ty),
) {
    let parsed = crate::parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = lower(ir).expect("supported result contract");
    module(ir, &image).expect("authentic image verifies");
    let (index, wrong) = select(&image);
    let mut altered = lower(ir).expect("same supported image");
    assert_eq!(image, altered);
    let function = &mut altered.functions[index];
    assert_ne!(function.result, wrong);
    let span = ir
        .program()
        .node(image.code[function.end.0 as usize - 1].source)
        .span;
    function.result = wrong;

    // Fault-inject only after checking the authentic declaration metadata,
    // so the body walk must cross-check its result rather than relying on
    // either the producer or the earlier metadata check. Never run the image.
    let mut verifier = Verify::new(ir.program(), &image, false).expect("authentic owner metadata");
    verifier.image = &altered;
    assert_eq!(
        verifier.verify().expect_err("result contract drift"),
        diagnose(span, "function return register type mismatch"),
    );
}

#[test]
fn admissio_connects_scalar_return_register_to_function_result() {
    check_return_boundary("id(x:z):z := x\n", lower::module, |image| {
        let wrong = scalar(&Type::Prim(Prim::N)).unwrap();
        assert!(matches!(image.functions[0].result, Ty::Scalar(_)));
        (0, wrong)
    });
}

#[test]
fn admissio_checks_exact_whole_return_type_not_only_its_kind() {
    check_return_boundary(
        "<< stream\nints(s:stream[z]):[z] := stream.collect s\nnats(s:stream[n]):[n] := stream.collect s\n",
        lower::islands,
        |image| {
            let result_for = |primitive| {
                let ty = Type::Seq(Box::new(Type::Prim(primitive)));
                let index = image.whole_types.iter().position(|t| t == &ty).unwrap();
                Ty::Whole(index as u16)
            };
            let ints = result_for(Prim::Z);
            let nats = result_for(Prim::N);
            let index = image.functions.iter().position(|f| f.result == ints).unwrap();
            (index, nats)
        },
    );
}

#[test]
fn generic_startup_leaf_sites_reject_forged_source_operation_window_and_evidence() {
    let parsed = crate::parser::parse("value:?z := ?1 7z\n! =>\n    ()\n").unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = lower::islands(ir).expect("ordinary initializer lowers");
    module(ir, &image).expect("authentic initializer verifies");
    let at = image
        .sites
        .iter()
        .position(|site| {
            matches!(site.callee,
        Callee::Native(native) if native.family == crate::hir::KernelFamily::Leaf)
        })
        .unwrap();
    for alteration in 0..5 {
        let mut altered = lower::islands(ir).unwrap();
        let site = &mut altered.sites[at];
        let Callee::Native(native) = &mut site.callee else {
            unreachable!()
        };
        match alteration {
            0 => native.operation = CoreOp::Absent,
            1 => native.origin = ExprId(usize::MAX),
            2 => site.operands.first = Reg(site.operands.first.0 + 1),
            3 => site.evidence = None,
            4 => native.family = crate::hir::KernelFamily::ClosedOptional,
            _ => unreachable!(),
        }
        assert!(
            module(ir, &altered).is_err(),
            "accepted alteration {alteration}"
        );
    }
}

#[test]
fn nested_match_descriptor_pools_are_bounded_by_verified_code_and_fully_consumed() {
    fn tree(depth: usize, indent: usize) -> String {
        if depth == 0 {
            return "+ 1z 0z".into();
        }
        let prefix = " ".repeat(indent + 4);
        format!(
            "?= x =>\n{prefix}0b : {}\n{prefix}1b : {}",
            tree(depth - 1, indent + 4),
            tree(depth - 1, indent + 4)
        )
    }
    let mut repeated_constants = false;
    let mut repeated_sites = false;
    for depth in 1..=5 {
        let source = format!(
            "choose(x:b):z := {}\n!^ =>\n    ! print (choose 0b)\n",
            tree(depth, 0)
        );
        let syntax = crate::parser::parse(&source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::islands(ir).unwrap();
        repeated_constants |= image.constants.len() > ir.program().arena.len();
        repeated_sites |= image.sites.len() > ir.program().arena.len();
        module(ir, &image).unwrap();
        for optimize in [false, true] {
            let run = |backend: crate::ExecutionBackend, max_work| {
                let mut output = Vec::new();
                let result = backend.during(|| {
                    prepared.run_with_host_execution_metrics(
                        &mut crate::FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        crate::RuntimeOptions {
                            optimize,
                            resources: crate::ResourcePolicy {
                                max_work,
                                ..crate::ResourcePolicy::default()
                            },
                        },
                        true,
                    )
                });
                (result, output)
            };
            let (reference, output) = run(crate::ExecutionBackend::Hir, usize::MAX);
            let (reference, _, logical) = reference.unwrap();
            assert_eq!(
                (reference.status, output.as_slice()),
                (0, b"1\n".as_slice())
            );
            let work = logical.unwrap().work_units;
            let (candidate, output) = run(crate::ExecutionBackend::Vm, usize::MAX);
            let (candidate, metrics, logical) = candidate.unwrap();
            assert_eq!(
                (candidate.status, output.as_slice()),
                (0, b"1\n".as_slice())
            );
            assert_eq!(logical.unwrap().work_units, work);
            assert!(metrics.scalar_vm_instructions > 0);
            assert_eq!(
                metrics.hir_dispatches
                    + metrics.hir_fallback_dispatches
                    + metrics.hir_root_action_entries,
                0
            );
            if depth == 3 {
                for limit in 1..=work {
                    let outcome = |backend| {
                        let (result, output) = run(backend, limit);
                        (result.map(|(out, _, _)| out.status), output)
                    };
                    assert_eq!(
                        outcome(crate::ExecutionBackend::Vm),
                        outcome(crate::ExecutionBackend::Hir),
                        "policy={optimize} work={limit}"
                    );
                }
            }
        }
        for oversized in [false, true] {
            let mut extra_constants = lower::islands(ir).unwrap();
            let entry = extra_constants.constants[0].clone();
            let count = if oversized {
                extra_constants.code.len() + 1
            } else {
                extra_constants.constants.len() + 1
            };
            extra_constants.constants.resize(count, entry);
            assert!(
                module(ir, &extra_constants).is_err(),
                "unconsumed constant pool depth={depth} oversized={oversized}"
            );
            let mut extra_sites = lower::islands(ir).unwrap();
            let entry = extra_sites.sites[0].clone();
            let count = if oversized {
                extra_sites.code.len() + 1
            } else {
                extra_sites.sites.len() + 1
            };
            extra_sites.sites.resize(count, entry);
            assert!(
                module(ir, &extra_sites).is_err(),
                "unconsumed site pool depth={depth} oversized={oversized}"
            );
        }
    }
    assert!(
        repeated_constants,
        "exercise the old source-arena constant ceiling"
    );
    assert!(
        repeated_sites,
        "exercise the old source-arena call-site ceiling"
    );
}
