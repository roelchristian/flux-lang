use super::*;
use crate::semantic::{prepare, Mode};

const SCALAR: &str = "
seed := 3n
plus(a: n, b: n): n := + a b
walk(x: n): n := ? =>
    = x 0n : seed
    = x 1n : plus x seed
    _ : plus x (walk (- x 1n))
answer := walk 5n
";

fn with_image(source: &str, run: impl FnOnce(ExecutionIr<'_>, ExecutableModule)) {
    let parsed = crate::parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let first = lower::module(ir).expect("supported scalar source");
    verify::module(ir, &first).unwrap();
    run(ir, first);
}

#[test]
fn deterministic_module_preserves_tail_arms_and_authored_call_order() {
    with_image(SCALAR, |ir, image| {
        assert_eq!(image, lower::module(ir).unwrap());
        assert_eq!(image.functions.len(), 4);
        assert_eq!(image.globals.len(), 2);
        assert!(image.code.iter().any(|x| x.op == Instruction::TailArm));
        assert!(image
            .code
            .iter()
            .any(|x| matches!(x.op, Instruction::BranchFalse { .. })));
        let (at, first) = image
            .code
            .iter()
            .enumerate()
            .find(|(_, x)| matches!(x.op, Instruction::Resolve(_)))
            .unwrap();
        assert!(matches!(image.code[at + 1].op, Instruction::Enter));
        assert_ne!(image.code[at + 1].source, first.source);
        let loaded = ir.program().node(image.code[at + 1].source);
        assert!(matches!(loaded.kind, crate::hir::ExprKind::Load(_)));
    });
}

#[test]
fn rejects_forged_branch_targets_registers_and_function_ownership() {
    with_image(SCALAR, |ir, mut image| {
        let branch = image
            .code
            .iter_mut()
            .find(|x| matches!(x.op, Instruction::BranchFalse { .. }))
            .unwrap();
        let Instruction::BranchFalse { cond: _, next } = &mut branch.op else {
            unreachable!()
        };
        let target = *next;
        *next = Pc(u32::MAX);
        assert!(verify::module(ir, &image)
            .unwrap_err()
            .message
            .contains("false edge"));
        let Instruction::BranchFalse { next, .. } = &mut image
            .code
            .iter_mut()
            .find(|x| matches!(x.op, Instruction::BranchFalse { .. }))
            .unwrap()
            .op
        else {
            unreachable!()
        };
        *next = target;
        let site = image
            .sites
            .iter()
            .position(|s| s.operands.len() == 2)
            .unwrap();
        image.sites[site].operands.first.0 ^= 1;
        assert!(verify::module(ir, &image)
            .unwrap_err()
            .message
            .contains("operand register"));
        image.sites[site].operands.first.0 ^= 1;
        image.functions[0].end = image.functions[1].end;
        assert!(verify::module(ir, &image).is_err());
    });
}

#[test]
fn rejects_forged_provenance_callee_arity_literal_and_evidence() {
    with_image(SCALAR, |ir, mut image| {
        image.sources[0].span.end += 1;
        assert!(verify::module(ir, &image)
            .unwrap_err()
            .message
            .contains("provenance"));
        image.sources[0].span.end -= 1;

        let site = image
            .sites
            .iter()
            .position(|x| matches!(x.callee, Callee::Direct(_)))
            .unwrap();
        let callee = image.sites[site].callee;
        image.sites[site].callee = Callee::Direct(FunctionId(u32::MAX));
        assert!(verify::module(ir, &image)
            .unwrap_err()
            .message
            .contains("call target"));
        image.sites[site].callee = callee;
        let Callee::Direct(id) = callee else {
            unreachable!()
        };
        image.functions[id.0 as usize].arity += 1;
        assert!(verify::module(ir, &image)
            .unwrap_err()
            .message
            .contains("arity"));
        image.functions[id.0 as usize].arity -= 1;

        let literal = image.constants[0].literal.clone();
        image.constants[0].literal = Literal::Bool(false);
        assert!(verify::module(ir, &image)
            .unwrap_err()
            .message
            .contains("constant"));
        image.constants[0].literal = literal;
        let site = image
            .sites
            .iter_mut()
            .find(|x| x.evidence.is_some())
            .unwrap();
        site.evidence = None;
        assert!(verify::module(ir, &image)
            .unwrap_err()
            .message
            .contains("evidence"));
    });
}

#[test]
fn declines_unsupported_declarations_and_action_only_modules() {
    for source in [
        "xs := [1n 2n]\n",
        "poly(x) := x\n",
        "id(x: n): n := x\nf := &(+ . 1n)\n",
        "!^ =>\n    ! print 42n\n",
    ] {
        let parsed = crate::parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        assert_eq!(
            describe(prepared.execution_ir()).unwrap(),
            "executable_ir\tdeclined\n"
        );
    }
}

#[test]
fn retains_unparsed_wide_atoms_in_unentered_arms() {
    // The exact literal exceeds ordinary compact representation, and
    // neither compiling nor verifying decides the execution's bit policy.
    with_image(
        "x := ? =>\n    1b : 7z\n    _ : 12345678901234567890123456789012345678901234567890z\n",
        |_, image| {
            assert!(image.constants.iter().any(|x| matches!(
                &x.literal,
                Literal::Numeric(token) if token.len() > 40
            )));
        },
    );
}

#[test]
fn admits_whole_mutually_recursive_scalar_groups() {
    with_image(
        "even(x: n): b := ? =>\n    = x 0n : 1b\n    _ : odd (- x 1n)\n\
         odd(x: n): b := ? =>\n    = x 0n : 0b\n    _ : even (- x 1n)\n\
         answer := even 7n\n",
        |_, image| {
            assert!(image.groups.iter().any(|g| g.end.0 - g.first.0 == 2));
            assert_eq!(image.globals.len(), 1);
            assert_eq!(
                image
                    .sites
                    .iter()
                    .filter(|site| matches!(site.callee, Callee::Direct(_)))
                    .count(),
                3
            );
        },
    );
}

#[test]
fn pure_typed_entry_has_its_own_range_and_no_global_slot() {
    let parsed = crate::parser::parse("value := 7n\n").unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let mut source = prepared.hir().clone();
    source.entry = Some(source.groups.remove(0).remove(0).body);
    let checked = ExecutionIr::admit(&source).unwrap();
    let image = ExecutableModule::admit(checked).unwrap().unwrap();
    assert_eq!(image.entry, Some(Entry::Scalar(FunctionId(0))));
    assert!(image.globals.is_empty());
    assert_eq!(image.functions[0].origin, Origin::Entry);
}

#[test]
fn authored_suspended_entry_stays_opaque_but_scalar_callees_are_admitted() {
    with_image(
        "twice(x: n): n := + x x\n! =>\n    twice 7n\n",
        |ir, mut image| {
            assert_eq!(image.entry, ir.program().entry.map(Entry::Reference));
            assert_eq!(image.functions.len(), 1);
            assert!(!image
                .code
                .iter()
                .any(|instruction| Some(instruction.source) == ir.program().entry));
            assert!(describe(ir).unwrap().contains("entry\treference\n"));
            image.entry = ir
                .program()
                .entry
                .map(|_| Entry::Reference(ExprId(usize::MAX)));
            assert!(verify::module(ir, &image)
                .unwrap_err()
                .message
                .contains("entry"));
        },
    );
}

#[test]
fn verifies_reference_ownership_and_indirect_operand_window() {
    with_image(
        "add(a:n, b:n):n := + a b\nf := &add\np := @ f 1n\nanswer := @ p (+ 2n 3n)\n",
        |ir, mut image| {
            let at = image
                .code
                .iter()
                .position(|x| matches!(x.op, Instruction::Reference { .. }))
                .unwrap();
            let Instruction::Reference { dest, function } = image.code[at].op else {
                unreachable!();
            };
            image.code[at].op = Instruction::Reference {
                dest,
                function: FunctionId(u32::MAX),
            };
            assert!(verify::module(ir, &image).is_err());
            image.code[at].op = Instruction::Reference { dest, function };

            let site = image
                .sites
                .iter_mut()
                .find(|s| s.callee == Callee::Indirect)
                .unwrap();
            site.callee = Callee::Direct(function);
            assert!(verify::module(ir, &image)
                .unwrap_err()
                .message
                .contains("call target"));
            let site = image
                .sites
                .iter_mut()
                .find(|s| s.callee == Callee::Direct(function))
                .unwrap();
            site.callee = Callee::Indirect;

            let signature = image.callable_types[0].clone();
            image.callable_types[0] =
                Type::Fun(Box::new(Type::Prim(Prim::Z)), Box::new(Type::Prim(Prim::N)));
            assert!(verify::module(ir, &image).is_err());
            image.callable_types[0] = signature;
            verify::module(ir, &image).unwrap();
        },
    );
}

#[test]
fn captura_verifies_source_owners_capture_indices_and_evidence_layouts() {
    let source = r#"
make(x:z):z -> z := =>
    f(y:z):z := + x y
    &f
pick(a:~a, b:~a, wanted:b):~a := ? =>
    wanted : a
    _ : b
!^ =>
    ! print @ (make 1z) 2z
    ! print pick 11z 13z 1b
"#;
    let program = crate::parser::parse(source).unwrap();
    let prepared = prepare(&program, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::islands(ir).unwrap();
    assert_eq!(image, lower::islands(ir).unwrap());
    verify::module(ir, &image).unwrap();
    let position = image
        .code
        .iter()
        .position(|entry| {
            matches!(
                entry.op,
                Instruction::Read {
                    binding: Binding::Capture { .. },
                    ..
                }
            )
        })
        .unwrap();
    let original = image.code[position].op.clone();
    let Instruction::Read {
        binding: Binding::Capture { ref mut slot, .. },
        ..
    } = image.code[position].op
    else {
        unreachable!()
    };
    *slot = u8::MAX;
    assert!(verify::module(ir, &image).is_err());
    image.code[position].op = original;

    let scoped = image
        .functions
        .iter()
        .position(|body| matches!(body.origin, Origin::Scoped { .. }))
        .unwrap();
    let original = image.functions[scoped].origin;
    image.functions[scoped].origin = Origin::Anonymous(ExprId(0));
    assert!(verify::module(ir, &image).is_err());
    image.functions[scoped].origin = original;

    let generic = image
        .functions
        .iter_mut()
        .find(|body| !body.variables.is_empty())
        .unwrap();
    generic.variables[0] ^= 1;
    assert!(verify::module(ir, &image).is_err());
}

#[test]
fn captura_declines_incomplete_dependencies_without_losing_unrelated_islands() {
    let source = r#"
bad(x:z):z := +/ [x]
caller(x:z):z := bad x
unrelated(x:z):z := + x 1z
!^ =>
    ! print (caller 3z, unrelated 4z)
"#;
    let program = crate::parser::parse(source).unwrap();
    let prepared = prepare(&program, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = lower::islands(ir).unwrap();
    verify::module(ir, &image).unwrap();
    assert_eq!(image.functions.len(), 1);
    let expected = ir
        .program()
        .groups
        .iter()
        .flatten()
        .find(|d| {
            matches!(
                ir.program().node(d.body).kind,
                ExprKind::Call(crate::hir::Target::Builtin(CoreOp::Add), _)
            )
        })
        .unwrap()
        .body;
    assert_eq!(
        image.code[image.functions[0].start.0 as usize].source,
        expected
    );
}
