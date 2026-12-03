use super::*;

#[test]
fn independently_rejects_same_signature_closure_and_reification_substitutions() {
    let syntax = crate::parser::parse(
        r#"pack(x:z): (z -> z, z -> z, z -> z, z -> z) := =>
    a(y:z):z := + x y
    b(y:z):z := - x y
    (&a, \u -> + x u, &b, \u -> - x u)
"#,
    )
    .unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    for make in [false, true] {
        let mut image = lower::islands(ir).expect("lower closure construction");
        verify::module(ir, &image).expect("admit original closure owners");
        let indexes = image
            .code
            .iter()
            .enumerate()
            .filter_map(|(i, located)| match located.op {
                Instruction::Capture(Capture::Make { .. }) if make => Some(i),
                Instruction::Capture(Capture::Reify { .. }) if !make => Some(i),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(indexes.len(), 2);
        match (
            image.code[indexes[0]].op.clone(),
            image.code[indexes[1]].op.clone(),
        ) {
            (
                Instruction::Capture(Capture::Make { dest, .. }),
                Instruction::Capture(Capture::Make { body, .. }),
            ) => image.code[indexes[0]].op = Instruction::Capture(Capture::Make { dest, body }),
            (
                Instruction::Capture(Capture::Reify { dest, .. }),
                Instruction::Capture(Capture::Reify { symbol, .. }),
            ) => image.code[indexes[0]].op = Instruction::Capture(Capture::Reify { dest, symbol }),
            _ => unreachable!(),
        }
        assert!(verify::module(ir, &image).is_err());
    }
}

#[test]
fn indirect_transfer_rejects_forged_prefix_and_identical_signature_body() {
    let syntax = crate::parser::parse(
        r#"a(x:z, y:z):z := + x y
b(x:z, y:z):z := - x y
apply_known(x:z):z := =>
    f := @ &a x
    @ f 9z
"#,
    )
    .unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    for wrong_prefix in [false, true] {
        let mut image = lower::islands(ir).unwrap();
        verify::module(ir, &image).unwrap();
        let selected = image
            .sites
            .iter_mut()
            .find(|site| matches!(site.callee, Callee::CapturedIndirect { bound: 1, .. }))
            .unwrap();
        if let Callee::CapturedIndirect { function, .. } = selected.callee {
            selected.callee = if wrong_prefix {
                Callee::CapturedIndirect { function, bound: 0 }
            } else {
                assert_eq!(function, FunctionId(0));
                Callee::CapturedIndirect {
                    function: FunctionId(1),
                    bound: 1,
                }
            };
        }
        assert!(verify::module(ir, &image).is_err());
    }
}

#[test]
fn contextual_capture_rejects_forged_lexical_head() {
    let source = include_str!("../../../../tests/fixtures/captura-ii/injected.flx");
    let syntax = crate::parser::parse(source).unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::islands(ir).unwrap();
    verify::module(ir, &image).unwrap();
    let instruction = image
        .code
        .iter_mut()
        .find(|located| matches!(located.op, Instruction::Capture(Capture::Pure { .. })))
        .unwrap();
    if let Instruction::Capture(Capture::Pure { head, .. }) = &mut instruction.op {
        *head += 1;
    }
    assert!(verify::module(ir, &image).is_err());
}
