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
fn transitus_rejects_forged_projection_slot_operand_and_source() {
    let input = include_str!("../../../../tests/fixtures/transitus/structural.flx");
    let parsed = crate::parser::parse(input).unwrap();
    let checked = prepare(&parsed, Mode::Script).unwrap();
    let ir = checked.execution_ir();
    let mut image = lower::islands(ir).expect("structural body islands");
    verify::module(ir, &image).unwrap();
    let site = image
        .code
        .iter()
        .position(|located| matches!(located.op, Instruction::Project { .. }))
        .unwrap();
    let original = image.code[site].clone();
    let Instruction::Project {
        dest,
        operand,
        field_slot,
    } = original.op
    else {
        unreachable!()
    };
    image.code[site].op = Instruction::Project {
        dest,
        operand,
        field_slot: field_slot ^ 1,
    };
    assert!(verify::module(ir, &image).is_err());
    image.code[site].op = Instruction::Project {
        dest,
        operand: dest,
        field_slot,
    };
    assert!(verify::module(ir, &image).is_err());
    image.code[site] = original;
    image.code[site].source = ExprId(usize::MAX);
    assert!(verify::module(ir, &image).is_err());
}

#[test]
fn transitus_projection_slots_admit_only_bounded_closed_structures() {
    use crate::types::Row;
    let integer = Type::Prim(Prim::Z);
    let open = Type::Record(Row {
        fields: vec![("x".into(), integer.clone())],
        tail: Some(1),
    });
    assert!(!structural_type(&open));
    assert!(structural_type(&Type::Tuple(vec![Type::Action(Box::new(
        integer.clone()
    ))])));
    assert!(structural_type(&Type::Tuple(vec![integer.clone(); 33])));
    let deep = (0..13).fold(integer, |item, _| Type::Tuple(vec![item]));
    assert!(structural_type(&deep));

    let source = "pick(pair:(!z,z)):!z := .1 pair\n";
    let syntax = crate::parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let image = lower::islands(ir).expect("an inert action remains transportable");
    verify::module(ir, &image).unwrap();
    let pick = &ir.program().groups[0][0];
    assert_eq!(image.functions.len(), 1);
    assert_eq!(
        image.functions[0]
            .origin
            .definition(ir.program())
            .unwrap()
            .body,
        pick.body
    );
    let (at, located) = image
        .code
        .iter()
        .enumerate()
        .find(|(_, located)| matches!(located.op, Instruction::Project { .. }))
        .unwrap();
    assert_eq!(located.source, pick.body);
    let Instruction::Project { dest, .. } = located.op else {
        unreachable!()
    };
    assert!(!image.has_dynamic_forces());
    assert!(!image.has_factory_forces());
    // Retaining an action through an exact checked projection does not
    // authorize an execution instruction or a dynamic-force claim.
    let mut forged = lower::islands(ir).unwrap();
    forged.code[at].op = Instruction::Action(ActionInstruction::Force { dest, action: dest });
    assert!(verify::module(ir, &forged).is_err());
    let mut forged = lower::islands(ir).unwrap();
    forged.dynamic_forces = true;
    assert!(verify::module(ir, &forged).is_err());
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

        let mut constants = image
            .code
            .iter()
            .enumerate()
            .filter(|(_, instruction)| matches!(instruction.op, Instruction::Constant { .. }));
        let (index, constant) = constants.next().unwrap();
        let source = constant.source;
        image.code[index].source = constants.next().unwrap().1.source;
        assert!(verify::module(ir, &image).is_err());
        image.code[index].source = source;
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
            describe_body_image(prepared.execution_ir()).unwrap(),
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
        |ir, image| {
            assert!(image.code.iter().any(|instruction| {
                matches!(instruction.op, Instruction::Constant { .. })
                    && matches!(
                        &ir.program().node(instruction.source).kind,
                        ExprKind::Literal(Literal::Numeric(token)) if token.len() > 40
                    )
            }));
        },
    );
}

#[test]
fn verifies_deep_initializers_and_actions_on_a_small_native_stack() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            // Prefix syntax admits this tree just below the parser's limit.
            // Give source preparation its own headroom, then exercise both
            // executable passes on the small embedding stack.
            let sum = format!("{}1z", "+ 1z ".repeat(254));
            let check_source = |source: &str| {
                stacker::grow(32 * 1024 * 1024, || {
                    let parsed = crate::parser::parse(source).unwrap();
                    prepare(&parsed, Mode::Script).unwrap().hir().clone()
                })
            };

            let eager = check_source(&format!("value := {sum}\n"));
            let ir = ExecutionIr::admit(&eager).unwrap();
            let image = lower::complete_startup(ir).expect("deep initializer");
            verify::module(ir, &image).unwrap();

            let entry = check_source(&format!("!^ =>\n    value := {sum}\n    ! print value\n"));
            let ir = ExecutionIr::admit(&entry).unwrap();
            let image = lower::actions_with_seeded_choices(ir).expect("deep action");
            verify::module_with_seeded_choices(ir, &image).unwrap();
        })
        .unwrap()
        .join()
        .unwrap();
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
fn unsupported_root_stays_opaque_but_scalar_callees_are_admitted() {
    with_image(
        "twice(x: n): n := + x x\n! =>\n    ! print (twice 7n)\n",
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
bad(x:z):z := +/ (@: &unrelated [x])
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

#[test]
fn mixed_match_islands_keep_unsupported_scrutinees_on_reference_path() {
    let source = r#"
choose(x:?z):z := ?= x =>
    ?0 : 6z
    ?1 value : + value 2z
mixed(x:b):z := ?= x =>
    0b : :z (# (=: &| [13z]))
    1b : 17z
aggregate(x:b):?z := ?= x =>
    0b : ?0
    1b : ?1 (:z (# (=: &| [19z])))
"#;
    let parsed = crate::parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::islands(ir).unwrap();
    assert_eq!(image, lower::islands(ir).unwrap());
    verify::module(ir, &image).unwrap();
    assert_eq!(image.functions.len(), 4);

    for (i, node) in ir.program().arena.iter().enumerate() {
        let ExprKind::Match { value, arms } = &node.kind else {
            continue;
        };
        let scope = ExprId(i);
        let inline_owned = image.code.iter().any(|code| {
            code.source == scope && matches!(code.op, Instruction::Control(ControlEdge::Arm { .. }))
        });
        // Group remains unowned; its native key avoids an unrelated authored
        // callback island while preserving the partial-match proof boundary.
        assert_eq!(
            inline_owned,
            matches!(ir.program().node(*value).ty, Type::Optional(_))
        );
        if !inline_owned {
            assert!(image
                .code
                .iter()
                .all(|code| code.source != scope && code.source != *value));
        }
        for (arm, checked) in arms.iter().enumerate() {
            let id = image.functions.iter().position(|body| {
                body.origin
                    == Origin::MatchArm {
                        scope,
                        arm: arm as u32,
                    }
            });
            let node = ir.program().node(checked.body);
            if scalar(&node.ty).is_none()
                || matches!(&node.kind, ExprKind::Call(_, args) if args.iter().any(|arg|
                    scalar(&ir.program().node(*arg).ty).is_none()
                    || matches!(ir.program().node(*arg).kind,
                        ExprKind::Call(crate::hir::Target::Builtin(CoreOp::Count), _))))
            {
                assert!(id.is_none(), "unsupported arm acquired a VM owner");
            } else {
                let function = &image.functions[id.expect("scalar arm")];
                assert_eq!(image.code[function.start.0 as usize].source, checked.body);
                assert_eq!(function.arity, 0);
                assert!(function.variables.is_empty());
            }
        }
    }

    let read = image
        .code
        .iter_mut()
        .find(|code| {
            matches!(
                code.op,
                Instruction::Read {
                    binding: Binding::Lexical(_),
                    ..
                }
            )
        })
        .expect("the selected arm loads its pattern binder from its lexical entry");
    let Instruction::Read { binding, .. } = &mut read.op else {
        unreachable!();
    };
    *binding = Binding::Formal(Reg(0));
    assert!(verify::module(ir, &image).is_err());
}

#[test]
fn continuatio_rejects_corrupted_match_arm_owner_and_signature() {
    let source = "choose(x:b):z := ?= (= (# (=: &| [7z])) 1n) =>\n    0b : 1z\n    1b : 2z\n";
    let parsed = crate::parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::islands(ir).unwrap();
    verify::module(ir, &image).unwrap();
    assert!(image
        .code
        .iter()
        .all(|i| !matches!(i.op, Instruction::Control(_))));
    let arms = image
        .functions
        .iter()
        .enumerate()
        .filter(|(_, body)| matches!(body.origin, Origin::MatchArm { .. }))
        .collect::<Vec<_>>();
    let [(position, first), (_, second)] = arms.as_slice() else {
        panic!("expected exactly two verified arm bodies");
    };
    let position = *position;
    let origin = first.origin;
    let other = second.origin;
    let Origin::MatchArm { scope, arm: 0 } = origin else {
        panic!("expected first arm owner");
    };
    let body = image.code[first.start.0 as usize].source;

    for forged in [
        Origin::MatchArm {
            scope,
            arm: u32::MAX,
        },
        Origin::MatchArm {
            scope: body,
            arm: 0,
        },
        Origin::MatchArm {
            scope: ExprId(usize::MAX),
            arm: 0,
        },
        // Same checked type does not make two distinct arms interchangeable.
        other,
    ] {
        image.functions[position].origin = forged;
        assert!(verify::module(ir, &image).is_err(), "{forged:?}");
    }
    image.functions[position].origin = origin;
    image.functions[position].arity = 1;
    assert!(verify::module(ir, &image).is_err());
    image.functions[position].arity = 0;
    image.functions[position].variables = Box::new([0]);
    assert!(verify::module(ir, &image).is_err());
    image.functions[position].variables = Box::new([]);
    let result = image.functions[position].result;
    image.functions[position].result = scalar(&Type::Prim(Prim::B)).unwrap();
    assert!(verify::module(ir, &image).is_err());
    image.functions[position].result = result;
    verify::module(ir, &image).unwrap();
}

#[test]
fn continuatio_verifies_typed_recovery_owners_without_compiling_protected_computations() {
    let source = r#"
problem ::
    | plain
    | detail z
    | other
recover(value:z^problem):z := ^= value =>
    plain : 7z
    detail payload : + payload 1z
    other : :z (# (=: &| [11z]))
"#;
    let parsed = crate::parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::islands(ir).unwrap();
    assert_eq!(image, lower::islands(ir).unwrap());
    verify::module(ir, &image).unwrap();

    let (scope, protected, arms) = ir
        .program()
        .arena
        .iter()
        .enumerate()
        .find_map(|(scope, node)| match &node.kind {
            ExprKind::Recover { result, arms } => Some((ExprId(scope), *result, arms)),
            _ => None,
        })
        .unwrap();
    assert!(image
        .code
        .iter()
        .all(|code| code.source != scope && code.source != protected));
    assert_eq!(image.functions.len(), 2);
    for (arm, function) in image.functions.iter().enumerate() {
        assert_eq!(
            function.origin,
            Origin::RecoveryArm {
                scope,
                arm: arm as u32,
            }
        );
        assert_eq!(image.code[function.start.0 as usize].source, arms[arm].body);
        assert_eq!(function.arity, 0);
        assert!(function.variables.is_empty());
    }
    assert!(image.code.iter().any(|code| matches!(
        code.op,
        Instruction::Read {
            binding: Binding::Lexical(_),
            ..
        }
    )));

    let first = image.functions[0].origin;
    for forged in [
        Origin::MatchArm { scope, arm: 0 },
        Origin::RecoveryArm {
            scope: protected,
            arm: 0,
        },
        Origin::RecoveryArm {
            scope,
            arm: u32::MAX,
        },
        image.functions[1].origin,
    ] {
        image.functions[0].origin = forged;
        assert!(verify::module(ir, &image).is_err(), "{forged:?}");
    }
    image.functions[0].origin = first;
    verify::module(ir, &image).unwrap();

    // A scalar protected operand is not a typed failure contract, even if
    // the selected handler's output would otherwise agree with the image.
    let mut raw = ir.program().clone();
    raw.arena[protected.0].ty = Type::Prim(Prim::Z);
    assert!(verify::module(ExecutionIr::from_prepared(&raw), &image).is_err());
}

#[test]
fn nucleus_authenticates_whole_registers_and_native_instruction_origins() {
    use super::super::{KernelFamily, NativeKernelSite};

    let source = r#"
<< arr
<< query
<< stream
mult(a:array[r], b:array[r]):array[r] := arr.mul a b
limited(q:query[.{key:z, slot:z}]):#.{key:z, slot:z} := query.run (query.limit 3n q)
prefix(input:stream[z]):[z] := stream.collect (stream.take 4000n input)
staged(a:array[r]):array[r] := -: -: a
shape(a:array[r]):[n] := dim a
!^ =>
    ! print 0z
"#;
    let program = crate::parser::parse(source).unwrap();
    let prepared = prepare(&program, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    assert!(lower::module(ir).is_none());
    let mut image = lower::islands(ir).unwrap();
    assert_eq!(image, lower::islands(ir).unwrap());
    verify::module(ir, &image).unwrap();
    assert_eq!(
        image.functions.len(),
        3,
        "staged numerical arithmetic and trivial shape reads must retain the HIR route"
    );

    let sites: Vec<_> = image
        .sites
        .iter()
        .filter_map(|site| match site.callee {
            Callee::Native(native) => Some(native),
            _ => None,
        })
        .collect();
    assert_eq!(sites.len(), 5);
    for required in [
        KernelFamily::Dense,
        KernelFamily::Query,
        KernelFamily::Stream,
    ] {
        assert!(sites.iter().any(|site| site.family == required));
    }
    let native_index = image
        .sites
        .iter()
        .position(|site| matches!(site.callee, Callee::Native(_)))
        .unwrap();
    let original = image.sites[native_index].callee;
    let Callee::Native(site) = original else {
        unreachable!()
    };
    let forged = [
        NativeKernelSite {
            origin: ExprId(usize::MAX),
            ..site
        },
        NativeKernelSite {
            operation: CoreOp::IoRead,
            ..site
        },
        NativeKernelSite {
            family: KernelFamily::Stream,
            ..site
        },
    ];
    for claim in forged {
        image.sites[native_index].callee = Callee::Native(claim);
        assert!(verify::module(ir, &image).is_err());
    }
    image.sites[native_index].callee = original;

    let Ty::Whole(id) = image.functions[0].registers[0] else {
        panic!("matrix formal should have a whole-value register type");
    };
    let entry = &mut image.whole_types[usize::from(id)];
    let original = std::mem::replace(entry, Type::Action(Box::new(Type::Prim(Prim::R))));
    assert!(verify::module(ir, &image).is_err());
    image.whole_types[usize::from(id)] = original;
    verify::module(ir, &image).unwrap();
}

#[test]
fn closed_root_action_owns_a_verified_scalar_tail() {
    with_image("! =>\n    + 20n 22n\n", |ir, image| {
        let scope = ir.program().entry.unwrap();
        let ExprKind::Block {
            tail: Some(body), ..
        } = ir.program().node(scope).kind
        else {
            panic!("fixture must be an authored action");
        };
        assert_eq!(image.closed_root_action(), Some((scope, FunctionId(0))));
        assert_eq!(image.functions[0].origin, Origin::RootActionTail { scope });
        assert_eq!(image.code[0].source, body);
        assert!(describe(ir).unwrap().contains("entry\tclosed_action\n"));

        let mut wrong = lower::module(ir).unwrap();
        wrong.entry = Some(Entry::ClosedAction {
            scope: body,
            tail: FunctionId(0),
        });
        assert!(verify::module(ir, &wrong).is_err());
        wrong.entry = Some(Entry::ClosedAction {
            scope,
            tail: FunctionId(1),
        });
        assert!(verify::module(ir, &wrong).is_err());
        let mut wrong = lower::module(ir).unwrap();
        wrong.functions[0].origin = Origin::Entry;
        assert!(verify::module(ir, &wrong).is_err());
        let mut wrong = lower::module(ir).unwrap();
        wrong.code[0].source = scope;
        assert!(verify::module(ir, &wrong).is_err());
        let mut wrong = lower::module(ir).unwrap();
        wrong.functions[0].result = scalar(&Type::Prim(Prim::Unit)).unwrap();
        assert!(verify::module(ir, &wrong).is_err());

        let mut malformed = ir.program().clone();
        let ExprKind::Block { suspended, .. } = &mut malformed.arena[scope.0].kind else {
            unreachable!();
        };
        *suspended = false;
        // Legacy raw HIR admission is deliberately unchanged. The new
        // independent executable verifier must reject this stronger claim.
        let raw = ExecutionIr::admit(&malformed).unwrap();
        assert!(verify::module(raw, &image)
            .unwrap_err()
            .message
            .contains("plain suspension"));
        assert!(ExecutableModule::admit(raw).unwrap().is_none());
    });
}

#[test]
fn integral_value_root_and_eager_startup_have_separate_checked_owners() {
    let parsed = crate::parser::parse("base := 20z\n! =>\n    + base 22z\n").unwrap();
    let ready = prepare(&parsed, Mode::Inspection).unwrap();
    let ir = ready.execution_ir();
    let scope = ir.program().entry.unwrap();
    let image = ExecutableModule::admit(ir).unwrap().unwrap();
    assert_eq!(image.globals, [FunctionId(0)]);
    assert_eq!(image.closed_root_action(), Some((scope, FunctionId(1))));
    assert_eq!(image.claim_startup(ir).unwrap().unwrap().steps().count(), 1);

    let mut forged = lower::module(ir).unwrap();
    forged.entry = Some(Entry::ClosedAction {
        scope,
        tail: FunctionId(0),
    });
    assert!(verify::module(ir, &forged).is_err());

    let mut forged = lower::module(ir).unwrap();
    forged.globals[0] = FunctionId(1);
    assert!(verify::module(ir, &forged).is_err());

    // Unsupported root code must not erase the earlier full scalar
    // declaration/startup image or construct an unchecked root claim.
    let parsed = crate::parser::parse("base := 20z\n! =>\n    # [base]\n").unwrap();
    let ready = prepare(&parsed, Mode::Script).unwrap();
    let ir = ready.execution_ir();
    let prior = ExecutableModule::admit(ir).unwrap().unwrap();
    assert_eq!(prior.entry, ir.program().entry.map(Entry::Reference));
    assert!(prior.claim_startup(ir).unwrap().is_some());
}

#[test]
fn closed_root_action_declines_other_action_or_binding_contracts() {
    for source in [
        "value := 1n\n! =>\n    local_value := value\n    local_value\n",
        "! =>\n    value := [1n]\n    # value\n",
        "!^ =>\n    ! print 1n\n",
        "!^ =>\n    1n\n",
    ] {
        let parsed = crate::parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let image = lower::module(prepared.execution_ir());
        assert!(
            image.is_none_or(|image| image.closed_root_action().is_none()),
            "{source}"
        );
    }
}

#[test]
fn closed_root_locals_verify_storage_order_visibility_and_provenance() {
    let source = "! =>\n    base := 20n\n    next := + base 2n\n    + base next\n";
    with_image(source, |ir, image| {
        assert!(image.closed_root_action().is_some());
        assert!(image.has_root_locals());
        let positions = |predicate: fn(&Instruction) -> bool| {
            image
                .code
                .iter()
                .enumerate()
                .filter_map(|(index, item)| predicate(&item.op).then_some(index))
                .collect::<Vec<_>>()
        };
        let prepare = positions(|op| matches!(op, Instruction::PrepareRootLocal { .. }));
        let store = positions(|op| matches!(op, Instruction::StoreRootLocal { .. }));
        let read = positions(|op| matches!(op, Instruction::ReadRootLocal { .. }));
        assert_eq!((prepare.len(), store.len(), read.len()), (2, 2, 3));
        assert!(prepare[0] < store[0] && store[0] < prepare[1]);
        assert!(prepare[1] < read[0] && read[0] < store[1] && store[1] < read[1]);

        for (at, replacement) in [
            (
                prepare[0],
                Instruction::PrepareRootLocal {
                    slot: 1,
                    span: Span::at(9),
                },
            ),
            (
                prepare[0],
                Instruction::PrepareRootLocal {
                    slot: 0,
                    span: Span::at(0),
                },
            ),
            (
                store[0],
                Instruction::StoreRootLocal {
                    slot: 1,
                    source: Reg(0),
                    span: Span::at(9),
                },
            ),
            (
                store[0],
                Instruction::StoreRootLocal {
                    slot: 0,
                    source: Reg(1),
                    span: Span::at(9),
                },
            ),
            (
                read[0],
                Instruction::ReadRootLocal {
                    dest: Reg(3),
                    slot: 1,
                },
            ),
        ] {
            let mut forged = lower::module(ir).unwrap();
            forged.code[at].op = replacement;
            assert!(verify::module(ir, &forged).is_err(), "instruction {at}");
        }
        let mut forged = lower::module(ir).unwrap();
        let result = forged.functions[0].result;
        forged.functions[0].registers =
            vec![result; MAX_ROOT_LOCAL_REGISTERS + 1].into_boxed_slice();
        assert!(verify::module(ir, &forged).is_err());
        let mut forged = lower::module(ir).unwrap();
        forged.code.swap(store[0], prepare[1]);
        assert!(verify::module(ir, &forged).is_err());
    });
}

#[test]
fn closed_root_locals_decline_forward_uses_and_unsupported_blocks() {
    let mut too_many = "! =>\n".to_owned();
    for i in 0..=MAX_ROOT_LOCALS {
        too_many.push_str(&format!("    slot{i} := 1n\n"));
    }
    too_many.push_str("    slot0\n");
    for source in [
        too_many.as_str(),
        "! =>\n    value := [1n]\n    # value\n",
        "! =>\n    inc(x:n):n := + x 1n\n    inc 1n\n",
        "! =>\n    value := ? 1b 1n 0n\n    value\n",
    ] {
        let parsed = crate::parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        assert!(lower::module(prepared.execution_ir()).is_none(), "{source}");
    }
    // A wide sequence of shallow definitions exceeds the register
    // proof without depending on the test thread's frontend stack.
    let mut register_heavy = "! =>\n".to_owned();
    for i in 0..MAX_ROOT_LOCALS {
        register_heavy.push_str(&format!("    slot{i} := + (+ 1n 2n) 3n\n"));
    }
    register_heavy.push_str("    slot0\n");
    let parsed = crate::parser::parse(&register_heavy).unwrap();
    assert!(lower::module(prepare(&parsed, Mode::Script).unwrap().execution_ir()).is_none());

    let source = "! =>\n    first := 1n\n    second := first\n    second\n";
    with_image(source, |ir, image| {
        let mut source = ir.program().clone();
        let root = source.entry.unwrap();
        let ExprKind::Block { steps, .. } = &mut source.arena[root.0].kind else {
            unreachable!()
        };
        steps.swap(0, 1);
        if let Ok(admitted) = ExecutionIr::admit(&source) {
            assert!(lower::module(admitted).is_none());
            assert!(verify::module(admitted, &image).is_err());
        }
    });
}

#[test]
fn closed_root_local_tail_checks_both_edges_and_join_register() {
    let source = include_str!("../../../../benchmarks/qualification/transitus/root-branch.flx");
    with_image(source, |ir, image| {
        assert!(image.has_root_locals());
        assert!(image.closed_root_action().is_some());
        let mut mutations = Vec::new();
        for (index, item) in image.code.iter().enumerate() {
            let replacement = match item.op {
                Instruction::BranchFalse { cond, .. } => Instruction::BranchFalse {
                    cond,
                    next: Pc((index + 1) as u32), // true arm
                },
                Instruction::Jump(_) => Instruction::Jump(Pc((index + 1) as u32)), // false arm
                Instruction::Move { dest, .. } => Instruction::Move { dest, source: dest },
                _ => continue,
            };
            mutations.push((index, item.source, replacement));
        }
        assert_eq!(mutations.len(), 4); // one false edge, one join, two writes
        for (index, source, replacement) in mutations {
            let mut forged = lower::module(ir).unwrap();
            forged.code[index].op = replacement;
            let error = verify::module(ir, &forged).unwrap_err();
            let diagnostic = error.structured().unwrap();
            assert_eq!(diagnostic.category, crate::diagnostic::Category::InvalidHir);
            assert_eq!(diagnostic.primary, ir.program().node(source).span);
        }
    });
}

#[test]
fn table_roundtrip_move_checks_the_authored_origin_and_operand_register() {
    let syntax = crate::parser::parse(
        "keep(rows:#.{x:z, | ~r}):#.{x:z, | ~r} := #: (:# rows)\n\
         !^ =>\n    ! print (keep #[.{x := 1z, tag := \"a\"}])\n",
    )
    .unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let origin = ir.program().groups[0][0].body;
    let skipped = ir.kernel_call(origin).unwrap().operands()[0];
    let admit = || lower::actions_with_seeded_choices(ir).expect("verified table round trip");
    let image = admit();
    verify::module_with_seeded_choices(ir, &image).unwrap();
    assert!(!image.code.iter().any(|located| located.source == skipped));
    let (index, dest) = image
        .code
        .iter()
        .enumerate()
        .find_map(|(index, located)| match located.op {
            Instruction::Move { dest, .. } if located.source == origin => Some((index, dest)),
            _ => None,
        })
        .unwrap();

    let mut forged = admit();
    forged.code[index].source = skipped;
    assert!(verify::module_with_seeded_choices(ir, &forged).is_err());
    let mut forged = admit();
    forged.code[index].op = Instruction::Move { dest, source: dest };
    assert!(verify::module_with_seeded_choices(ir, &forged).is_err());
}

#[test]
fn closed_root_local_tail_declines_nested_and_multi_predicate_control() {
    for tail in [
        "? (= base 1n) (? (= base 2n) 3n 4n) base",
        "? =>\n        = base 0n : 0n\n        = base 1n : 1n\n        _ : base",
        "+ 1n (? (= base 0n) 0n base)",
    ] {
        let source = format!("! =>\n    base := 42n\n    {tail}\n");
        let parsed = crate::parser::parse(&source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        assert!(lower::module(prepared.execution_ir()).is_none(), "{source}");
    }
}

#[test]
fn ordinary_suspension_verifies_owned_body_and_force_operand() {
    let text =
        include_str!("../../../../benchmarks/qualification/transitus/ordinary-suspension.flx");
    with_image(text, |ir, image| {
        let (outer_scope, root) = image.closed_root_action().unwrap();
        let body = image.action_block(FunctionId(1)).unwrap();
        assert_ne!(body.scope, outer_scope);
        assert_eq!(image.nested_action(body.scope), Some(body));
        assert_ne!(body.function, root);
        assert!(image.nested_action(outer_scope).is_none());
        let mut constructs = 0;
        let mut force_sites = 0;
        for (pc, located) in image.code.iter().enumerate() {
            let op = match located.op {
                Instruction::SuspendBlock { dest, .. } => {
                    constructs += 1;
                    Instruction::SuspendBlock {
                        dest,
                        function: root,
                    }
                }
                Instruction::ForceBlock { dest, function, .. } => {
                    force_sites += 1;
                    Instruction::ForceBlock {
                        dest,
                        action: dest,
                        function,
                    }
                }
                _ => continue,
            };
            let mut forged = lower::module(ir).unwrap();
            forged.code[pc].op = op;
            let failed = verify::module(ir, &forged).unwrap_err();
            let diagnostic = failed.structured().unwrap();
            assert_eq!(diagnostic.primary, ir.program().node(located.source).span);
        }
        assert_eq!((constructs, force_sites), (1, 2));
        let mut forged = lower::module(ir).unwrap();
        forged.functions[1].origin = Origin::NestedActionBody { scope: outer_scope };
        assert!(verify::module(ir, &forged).is_err());
        let mut forged = lower::module(ir).unwrap();
        let result = forged.functions[1].result;
        forged.functions[1].registers = vec![result; MAX_ROOT_LOCAL_REGISTERS].into_boxed_slice();
        assert!(verify::module(ir, &forged).is_err());
    });
}

#[test]
fn direct_scalar_recovery_verifies_owner_registers_and_success_edge() {
    let source = include_str!("../../../../benchmarks/qualification/transitus/root-recovery.flx");
    with_image(source, |ir, mut image| {
        let (index, original) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(i, at)| {
                matches!(at.op, Instruction::RecoverScalarResult { .. })
                    .then_some((i, at.op.clone()))
            })
            .unwrap();
        let Instruction::RecoverScalarResult {
            dest,
            result,
            handler,
            success,
        } = original
        else {
            unreachable!("recovery opcode");
        };
        for invalid in [
            Instruction::RecoverScalarResult {
                dest,
                result,
                handler,
                success: Pc(success.0 - 1),
            },
            Instruction::RecoverScalarResult {
                dest,
                result,
                handler: image.code[index].source,
                success,
            },
            Instruction::RecoverScalarResult {
                dest,
                result: dest,
                handler,
                success,
            },
        ] {
            image.code[index].op = invalid;
            assert!(verify::module(ir, &image).is_err());
        }
        image.code[index].op = original;
        verify::module(ir, &image).unwrap();

        // The enter marker is execution evidence, not a skippable annotation.
        let arm = image
            .code
            .iter_mut()
            .find(|at| at.source == handler && at.op == Instruction::EnterRecoveryArm)
            .unwrap();
        arm.op = Instruction::Enter;
        assert!(verify::module(ir, &image).is_err());
    });
}

#[test]
fn transitus_tuple_rejects_forged_preflight_child_end_and_provenance() {
    let input = include_str!("../../../../tests/fixtures/transitus/tuple.flx");
    let parsed = crate::parser::parse(input).unwrap();
    let checked = prepare(&parsed, Mode::Script).unwrap();
    let ir = checked.execution_ir();
    let mut image = lower::islands(ir).expect("tuple body islands");
    verify::module(ir, &image).unwrap();

    let begin = image
        .code
        .iter()
        .position(|located| matches!(located.op, Instruction::BeginTuple { .. }))
        .unwrap();
    assert_eq!(image.code[begin - 1].op, Instruction::Enter);
    assert_eq!(image.code[begin + 1].op, Instruction::Enter);
    assert_ne!(image.code[begin + 1].source, image.code[begin].source);
    let saved = image.code[begin].clone();
    image.code[begin].op = Instruction::BeginTuple { width: 0 };
    assert!(verify::module(ir, &image).is_err());
    image.code[begin] = saved;

    let pushes: Vec<_> = image
        .code
        .iter()
        .enumerate()
        .filter_map(|(i, located)| {
            if let Instruction::PushTuple { child } = located.op {
                Some((i, child))
            } else {
                None
            }
        })
        .collect();
    let (i, original) = pushes[0];
    assert_ne!(original, pushes[1].1);
    image.code[i].op = Instruction::PushTuple { child: pushes[1].1 };
    assert!(verify::module(ir, &image).is_err());
    image.code[i].op = Instruction::PushTuple { child: original };

    let end = image
        .code
        .iter()
        .position(|located| matches!(located.op, Instruction::FinishTuple { .. }))
        .unwrap();
    let original = image.code[end].clone();
    image.code[end].op = Instruction::FinishTuple {
        dest: Reg(u16::MAX),
    };
    assert!(verify::module(ir, &image).is_err());
    image.code[end] = original;
    image.code[end].source = ExprId(usize::MAX);
    assert!(verify::module(ir, &image).is_err());
}

#[test]
fn closed_optional_native_call_rejects_forged_context_evidence() {
    const SOURCE: &str = "\
injected(x : z) : ?z := @1 x
explicit(x : z) : ?z := ?1 x
present(x : ?z) : b := ?+ x
extract(x : ?z) : z := ?! x
";
    let syntax = crate::parser::parse(SOURCE).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::islands(ir).unwrap();
    verify::module(ir, &image).unwrap();
    let present_sites: Vec<_> = image
        .sites
        .iter()
        .enumerate()
        .filter_map(|(index, site)| match site.callee {
            Callee::Native(native) if native.operation == CoreOp::Present => {
                assert_eq!(native.family, crate::hir::KernelFamily::ClosedOptional);
                Some((index, native))
            }
            _ => None,
        })
        .collect();
    let [(index, native), (_, other)] = present_sites.as_slice() else {
        panic!("expected independent explicit and contextual injection sites");
    };
    for forged in [
        crate::hir::NativeKernelSite {
            family: crate::hir::KernelFamily::Dense,
            ..*native
        },
        crate::hir::NativeKernelSite {
            operation: CoreOp::ActionPure,
            ..*native
        },
        crate::hir::NativeKernelSite {
            operation: CoreOp::Unwrap,
            ..*native
        },
        *other,
    ] {
        image.sites[*index].callee = Callee::Native(forged);
        assert!(verify::module(ir, &image).is_err(), "{forged:?}");
    }
    image.sites[*index].callee = Callee::Native(*native);
    let checked_evidence = image.sites[*index].evidence.clone();
    image.sites[*index].evidence = Some(crate::core::operation::Operation::ScalarLift);
    assert!(verify::module(ir, &image)
        .unwrap_err()
        .message
        .contains("evidence"));
    image.sites[*index].evidence = checked_evidence;
    verify::module(ir, &image).unwrap();
}

#[test]
fn rejects_forged_return_handoffs_without_reclassifying_partial_calls() {
    let source = "\
add(a:n,b:n):n := + a b
partial := @ &add 40n
answer := + (add 1n 2n) (@ partial 3n)
";
    with_image(source, |ir, mut image| {
        let find_call = |want: fn(Callee) -> bool, transfers| {
            image
                .code
                .iter()
                .position(|instruction| match instruction.op {
                    Instruction::Call { site, resume, .. } => {
                        want(image.sites[site.0 as usize].callee) && resume.is_some() == transfers
                    }
                    _ => false,
                })
                .unwrap()
        };
        let immediate = find_call(|callee| matches!(callee, Callee::Indirect), false);
        let direct = find_call(|callee| matches!(callee, Callee::Direct(_)), true);
        let indirect = find_call(|callee| matches!(callee, Callee::Indirect), true);
        for pc in [direct, indirect] {
            let previous = image.code[pc].op.clone();
            let Instruction::Call { dest, site, .. } = previous else {
                unreachable!();
            };
            let other_call = if pc == direct { indirect } else { direct };
            for resume in [
                None,
                Some(Pc(pc as u32 + 1)),
                Some(Pc(other_call as u32 + 2)),
                Some(image.functions[0].start),
                Some(Pc(u32::MAX)),
            ] {
                image.code[pc].op = Instruction::Call { dest, site, resume };
                let err = verify::module(ir, &image).unwrap_err();
                assert!(err.message.contains("call continuation"), "{err:?}");
            }
            image.code[pc].op = Instruction::Call {
                dest: Reg(dest.0 ^ 1),
                site,
                resume: Some(Pc(pc as u32 + 2)),
            };
            assert!(verify::module(ir, &image)
                .unwrap_err()
                .message
                .contains("destination"));
            image.code[pc].op = previous;
        }
        let Instruction::Call { resume, .. } = &mut image.code[immediate].op else {
            unreachable!();
        };
        *resume = Some(Pc(immediate as u32 + 2));
        assert!(verify::module(ir, &image)
            .unwrap_err()
            .message
            .contains("call continuation"));
    });
}

#[test]
fn native_scalar_site_cannot_claim_an_ordinary_return_handoff() {
    let source =
        include_str!("../../../../benchmarks/qualification/transitus/ordinary-suspension.flx");
    with_image(source, |ir, mut image| {
        assert!(image.closed_root_action().is_some());
        assert!(image
            .code
            .iter()
            .any(|at| matches!(at.op, Instruction::ForceBlock { .. })));
        let (pc, call) = image
            .code
            .iter_mut()
            .enumerate()
            .find_map(|(pc, at)| {
                matches!(at.op, Instruction::Call { .. }).then_some((pc, &mut at.op))
            })
            .unwrap();
        let Instruction::Call { site, resume, .. } = call else {
            unreachable!()
        };
        let site = *site;
        assert!(resume.is_none());
        *resume = Some(Pc(pc as u32 + 2));
        assert!(verify::module(ir, &image)
            .unwrap_err()
            .message
            .contains("call continuation"));

        // A scalar builtin cannot acquire the ABI of an authored indirect
        // application merely by swapping the descriptor.
        let Instruction::Call { resume, .. } = &mut image.code[pc].op else {
            unreachable!()
        };
        *resume = None;
        image.sites[site.0 as usize].callee = Callee::Indirect;
        assert!(verify::module(ir, &image)
            .unwrap_err()
            .message
            .contains("invalid or unsupported call target"));
    });
}

mod imperium;

#[test]
fn mixed_action_image_rejects_same_type_foreign_owners_and_destinations() {
    let source = r#"
inc(x:n):n := + x 1n
dec(x:n):n := - x 1n
! =>
    action := ! =>
        + (inc 4n) (dec 5n)
    ! action
"#;
    with_image(source, |ir, image| {
        let (_, root) = image.closed_root_action().unwrap();
        assert_ne!(root, FunctionId(0));
        let (force, dest, action, function) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(at, op)| {
                if let Instruction::ForceBlock {
                    dest,
                    action,
                    function,
                } = op.op
                {
                    Some((at, dest, action, function))
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(
            image.functions[root.0 as usize].result,
            image.functions[function.0 as usize].result
        );
        let mut forged = lower::module(ir).unwrap();
        forged.code[force].op = Instruction::ForceBlock {
            dest,
            action,
            function: root,
        };
        assert!(verify::module(ir, &forged).is_err());

        let (at, dest, site, resume) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(at, op)| {
                if let Instruction::Call {
                    dest,
                    site,
                    resume: Some(resume),
                } = op.op
                {
                    Some((at, dest, site, resume))
                } else {
                    None
                }
            })
            .unwrap();
        let caller = &image.functions[function.0 as usize];
        let other = caller
            .registers
            .iter()
            .enumerate()
            .find_map(|(slot, ty)| {
                (slot != usize::from(dest.0) && *ty == caller.registers[usize::from(dest.0)])
                    .then_some(Reg(slot as u16))
            })
            .unwrap();
        let Callee::Direct(original) = image.sites[site.0 as usize].callee else {
            unreachable!()
        };
        let foreign = if original == FunctionId(0) {
            FunctionId(1)
        } else {
            FunctionId(0)
        };
        for op in [
            Instruction::Call {
                dest: other,
                site,
                resume: Some(resume),
            },
            Instruction::Call {
                dest,
                site,
                resume: Some(image.functions[root.0 as usize].start),
            },
            Instruction::Call {
                dest,
                site,
                resume: Some(Pc(resume.0 - 1)),
            },
        ] {
            let mut forged = lower::module(ir).unwrap();
            forged.code[at].op = op;
            let failed = verify::module(ir, &forged).unwrap_err();
            assert_eq!(
                failed.structured().unwrap().primary,
                image.span(image.code[at].source)
            );
        }
        let mut forged = lower::module(ir).unwrap();
        forged.sites[site.0 as usize].callee = Callee::Direct(foreign);
        assert!(verify::module(ir, &forged).is_err());
    });
}

#[test]
fn mensura_v_independent_image_admission_rejects_forged_shape_call_or_resume() {
    let source = include_str!("../../../../tests/fixtures/transitus/mensura.flx");
    let syntax = crate::parser::parse(source).unwrap();
    let checked = prepare(&syntax, Mode::Script).unwrap();
    let ir = checked.execution_ir();
    let mut image = lower::islands(ir).expect("checked shape islands");
    verify::module(ir, &image).unwrap();

    let (index, shape) = image
        .sites
        .iter()
        .enumerate()
        .find_map(|(index, site)| match site.callee {
            Callee::Shaped(shape) if shape.returns_shape => Some((index, shape)),
            _ => None,
        })
        .expect("actual result-guard site");
    for forged in [
        Callee::Direct(shape.target),
        Callee::Shaped(ShapeSite {
            body: shape.origin,
            ..shape
        }),
        Callee::Shaped(ShapeSite {
            origin: shape.body,
            ..shape
        }),
        Callee::Shaped(ShapeSite {
            returns_shape: false,
            ..shape
        }),
    ] {
        image.sites[index].callee = forged;
        assert!(verify::module(ir, &image).is_err(), "{forged:?}");
    }
    image.sites[index].callee = Callee::Shaped(shape);
    let instruction = image
        .code
        .iter_mut()
        .find(|instruction| {
            matches!(instruction.op, Instruction::Call { site, .. } if site.0 as usize == index)
        })
        .expect("source-owned shaped call");
    let Instruction::Call { resume, .. } = &mut instruction.op else {
        unreachable!()
    };
    // Jump to a different function's start, even though a register there
    // can have the very same admitted array type.
    *resume = Some(image.functions[shape.target.0 as usize].start);
    assert!(verify::module(ir, &image).is_err());
}

#[test]
fn nucleus_dense_view_sites_bind_source_operation_and_exact_result_type() {
    use super::super::{KernelFamily, NativeKernelSite};
    let source = r#"
<< arr
view(starts:[n], counts:[n], input:array[z]):array[z] := |: (arr.sect starts counts input)
list_transpose(input:[[z]]):[[z]] := |: input
stamp ::
    | ticket z
nominal_transpose(input:array[stamp]):array[stamp] := |: input
"#;
    let parsed = crate::parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::islands(ir).expect("closed primitive dense view");
    verify::module(ir, &image).unwrap();

    let native = image
        .sites
        .iter()
        .enumerate()
        .filter_map(|(index, site)| match site.callee {
            Callee::Native(route) => Some((index, route)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        native.len(),
        3,
        "admit dense and sequence views: {native:?}"
    );
    let (section_index, section) = native
        .iter()
        .find(|(_, route)| route.operation == CoreOp::ArraySection)
        .unwrap();
    let (_, transpose) = native
        .iter()
        .find(|(_, route)| {
            route.operation == CoreOp::Transpose && route.family == KernelFamily::Dense
        })
        .unwrap();
    assert_eq!(section.family, KernelFamily::Dense);
    assert!(native.iter().any(|(_, route)| {
        route.operation == CoreOp::Transpose && route.family == KernelFamily::Leaf
    }));

    let original = image.sites[*section_index].callee;
    for forged in [
        NativeKernelSite {
            origin: transpose.origin,
            ..*section
        },
        NativeKernelSite {
            operation: CoreOp::ArrayAxes,
            ..*section
        },
        NativeKernelSite {
            family: KernelFamily::Query,
            ..*section
        },
    ] {
        image.sites[*section_index].callee = Callee::Native(forged);
        assert!(verify::module(ir, &image).is_err());
    }
    image.sites[*section_index].callee = original;
    let whole = image
        .whole_types
        .iter()
        .position(|ty| ty.array_element() == Some(&Type::Prim(Prim::Z)))
        .expect("a closed dense integer slot");
    let mut changed = image.whole_types[whole].clone();
    let Type::Applied(_, arguments) = &mut changed else {
        panic!("expected a dense array type");
    };
    arguments[0] = Type::Prim(Prim::R);
    let original_type = std::mem::replace(&mut image.whole_types[whole], changed);
    assert!(verify::module(ir, &image).is_err());
    image.whole_types[whole] = original_type;
    verify::module(ir, &image).unwrap();

    for evidence in [None, Some(Operation::Builtin("arr.axes".into()))] {
        let mut forged_source = ir.program().clone();
        forged_source.arena[section.origin.0].evidence = evidence;
        // General HIR validation may reject first; otherwise the executable
        // gate must still require this call's own checked witness.
        if let Ok(forged_ir) = ExecutionIr::admit(&forged_source) {
            assert!(NativeKernelSite::admit(forged_ir, section.origin).is_none());
            assert!(verify::module(forged_ir, &image).is_err());
        }
    }
}

#[test]
fn optional_default_verifier_rejects_a_foreign_destination_and_join() {
    let syntax = crate::parser::parse("a := ?? 9z (?1 4z)\n").unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = ExecutableModule::admit_complete_startup(ir)
        .unwrap()
        .unwrap();
    let (index, stored, dest, join) = image
        .code
        .iter()
        .enumerate()
        .find_map(|(index, instruction)| match instruction.op {
            Instruction::OptionalDefault { stored, dest, join } => {
                Some((index, stored, dest, join))
            }
            _ => None,
        })
        .unwrap();
    for op in [
        Instruction::OptionalDefault {
            stored,
            dest: stored,
            join,
        },
        Instruction::OptionalDefault {
            stored,
            dest,
            join: Pc(join.0 - 1),
        },
    ] {
        let original = std::mem::replace(&mut image.code[index].op, op);
        assert!(verify::module(ir, &image).is_err());
        image.code[index].op = original;
    }
}
