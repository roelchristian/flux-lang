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
    let mut verifier = Verify::new(ir.program(), &image).expect("authentic owner metadata");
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
