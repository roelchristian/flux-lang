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

#[test]
fn vocatio_source_verifier_rebuilds_each_lexical_evidence_transfer() {
    let source = include_str!("../../../../tests/fixtures/captura-ii/inherited-constructor.flx");
    let syntax = crate::parser::parse(source).unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::actions(ir).expect("lower the lexical constructor cohort");
    verify::module(ir, &image).expect("verify original lexical evidence");
    ownership::assemble(ir, [None, None, Some(&image)])
        .expect("seal physical ownership and resume for the checked evidence sites");
    let sites = image
        .sites
        .iter()
        .enumerate()
        .filter_map(|(index, site)| {
            let Callee::WithEvidence(proof) = site.callee else {
                return None;
            };
            Some((index, proof))
        })
        .collect::<Vec<_>>();
    assert_eq!(sites.len(), 3);
    assert!(sites
        .iter()
        .any(|(_, proof)| proof.witness == CallWitness::Optional));
    assert!(sites
        .iter()
        .any(|(_, proof)| proof.witness == CallWitness::Sequence));
    assert!(sites
        .iter()
        .any(|(_, proof)| matches!(proof.witness, CallWitness::Lexical(_))));
    for (index, proof) in sites {
        let (caller, at, dest, resume) = image
            .functions
            .iter()
            .enumerate()
            .find_map(|(caller, owner)| {
                (owner.start.0..owner.end.0).find_map(|at| {
                    let Instruction::Call {
                        site,
                        dest,
                        resume: Some(resume),
                    } = image.code[at as usize].op
                    else {
                        return None;
                    };
                    (site.0 as usize == index).then_some((
                        FunctionId(caller as u32),
                        Pc(at),
                        dest,
                        resume,
                    ))
                })
            })
            .expect("locate the verified physical call and return edge");
        let returned = image
            .return_site(caller, at, proof.function)
            .expect("physical return lookup accepts the verified lexical evidence call");
        assert_eq!(
            (returned.caller, returned.dest, returned.resume),
            (caller, dest, resume)
        );
        assert!(image.return_site(caller, at, FunctionId(0)).is_none());
        let authored = image.code[at.0 as usize].op.clone();
        image.code[at.0 as usize].op = Instruction::Call {
            dest,
            site: CallId(index as u32),
            // The authored Finish exists here, but is not the ordinary
            // return destination even with the same callable and types.
            resume: Some(Pc(at.0 + 1)),
        };
        assert!(image.return_site(caller, at, proof.function).is_none());
        assert!(verify::module(ir, &image).is_err());
        assert!(ownership::assemble(ir, [None, None, Some(&image)]).is_err());
        image.code[at.0 as usize].op = authored;
        for forged in [
            Callee::WithEvidence(EvidenceSite {
                witness: match proof.witness {
                    CallWitness::Optional => CallWitness::Sequence,
                    CallWitness::Sequence => CallWitness::Optional,
                    CallWitness::Lexical(head) => CallWitness::Lexical(head + 1),
                },
                ..proof
            }),
            Callee::WithEvidence(EvidenceSite {
                head: proof.head + 1,
                ..proof
            }),
            Callee::Direct(proof.function),
        ] {
            image.sites[index].callee = forged;
            assert!(verify::module(ir, &image).is_err());
        }
        image.sites[index].callee = Callee::WithEvidence(proof);
    }
}

#[test]
fn vocatio_factory_flow_cannot_be_replaced_by_a_same_typed_sibling_closure() {
    let syntax = crate::parser::parse(
        r#"make(seed:n):n->n := \x -> + seed x
other(seed:n):n->n := \x -> + seed (+ 1n x)
run(seed:n,x:n):n := @ (make seed) x
"#,
    )
    .unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::islands(ir).expect("admitted factory graph");
    verify::module(ir, &image).unwrap();
    let (site, function) = image
        .sites
        .iter()
        .enumerate()
        .find_map(|(index, site)| match site.callee {
            Callee::CapturedIndirect { function, bound: 0 } => Some((index, function)),
            _ => None,
        })
        .expect("factory result has its actual closure owner");
    let sibling = image
        .functions
        .iter()
        .enumerate()
        .find(|(i, entry)| {
            *i != function.0 as usize && matches!(entry.origin, Origin::Anonymous(_))
        })
        .map(|(i, _)| FunctionId(i as u32))
        .expect("same typed foreign closure");
    image.sites[site].callee = Callee::CapturedIndirect {
        function: sibling,
        bound: 0,
    };
    assert!(verify::module(ir, &image).is_err());
}

#[test]
fn vocatio_shaped_indirect_call_keeps_exact_contract_owner_and_prefix() {
    let syntax = crate::parser::parse(
        r#"pick(x:[|z | 2], unused:n):[|z | 2] := x
other(x:[|z | 3], unused:n):[|z | 3] := x
run(x:[|z]):[|z] := @ (@ &pick x) 9n
"#,
    )
    .unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::islands(ir).expect("admitted shaped application");
    verify::module(ir, &image).unwrap();
    let (site, owner) = image
        .sites
        .iter()
        .enumerate()
        .find_map(|(index, call)| match call.callee {
            Callee::CapturedIndirect { function, bound: 1 } => Some((index, function)),
            _ => None,
        })
        .expect("the second application consumes the checked prefix");
    let sibling = image
        .functions
        .iter()
        .enumerate()
        .find(|(i, function)| {
            *i != owner.0 as usize
                && function.arity == 2
                && function.result == image.functions[owner.0 as usize].result
        })
        .map(|(i, _)| FunctionId(i as u32))
        .expect("same erased type with a different shape contract");
    for (function, bound) in [(sibling, 1), (owner, 0)] {
        image.sites[site].callee = Callee::CapturedIndirect { function, bound };
        assert!(verify::module(ir, &image).is_err());
    }
}

#[test]
fn vocatio_finite_choice_proves_both_ordered_targets_prefixes_and_resume() {
    let syntax = crate::parser::parse(
        r#"add(a:n,b:n):n := + a b
curry(a:n):n->n := \b -> * a b
sibling(a:n,b:n):n := + a (+ b 1n)
pick(flag:b):n->n->n := ? flag &add &curry
run(flag:b):n := @ (@ (pick flag) 3n) 4n
"#,
    )
    .unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::islands(ir).expect("closed two-target flow");
    verify::module(ir, &image).unwrap();
    let (site, targets) = image
        .sites
        .iter()
        .enumerate()
        .find_map(|(i, call)| match call.callee {
            Callee::CapturedChoice(targets) if targets.iter().all(|t| t.bound == 0) => {
                Some((i, targets))
            }
            _ => None,
        })
        .expect("the first mixed stage accepts a genuine partial or a callable result");
    let [first, second] = targets;
    let arities = targets.map(|t| image.functions[t.function.0 as usize].arity);
    assert_eq!(arities, [2, 1]);
    let sibling = image
        .functions
        .iter()
        .enumerate()
        .find(|(i, candidate)| *i != first.function.0 as usize && candidate.arity == 2)
        .map(|(i, _)| FunctionId(i as u32))
        .expect("foreign same-type declaration");
    for wrong in [
        Callee::CapturedChoice([
            CapturedTarget {
                function: sibling,
                ..first
            },
            second,
        ]),
        Callee::CapturedChoice([second, first]),
        Callee::CapturedChoice([first, first]),
        Callee::CapturedChoice([CapturedTarget { bound: 1, ..first }, second]),
        Callee::CapturedIndirect {
            function: second.function,
            bound: 0,
        },
    ] {
        image.sites[site].callee = wrong;
        assert!(verify::module(ir, &image).is_err(), "{wrong:?}");
    }
    image.sites[site].callee = Callee::CapturedChoice(targets);
    let instruction = image
        .code
        .iter_mut()
        .find(|loc| {
            matches!(loc.op, Instruction::Call { site: call, resume: Some(_), .. }
            if call.0 as usize == site)
        })
        .expect("mixed partial/ordinary site still needs an exact ordinary resume");
    let Instruction::Call { resume, .. } = &mut instruction.op else {
        unreachable!()
    };
    *resume = None;
    assert!(verify::module(ir, &image).is_err());
}

#[test]
fn vocatio_formals_reject_same_signature_donor_forgery() {
    let source = "inc(x:z):z := + x 1z\ndec(x:z):z := - x 1z\nrecv(x:z,f:z->z):z := @ f x\n!^ =>\n    ! print (recv 3z &inc, dec 3z)\n";
    let syntax = crate::parser::parse(source).unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let mut image = lower::actions_with_formals(ir).unwrap();
    verify::module_with_formals(ir, &image).unwrap();
    assert!(verify::module(ir, &image).is_err());

    let (site, original) = image
        .sites
        .iter()
        .enumerate()
        .find_map(|(i, site)| match site.callee {
            Callee::CapturedIndirect { function, bound: 0 } => Some((i, function)),
            _ => None,
        })
        .unwrap();
    let original_info = &image.functions[original.0 as usize];
    let sibling = image
        .functions
        .iter()
        .enumerate()
        .find_map(|(i, peer)| {
            (original.0 as usize != i
                && matches!(peer.origin, Origin::Named { .. })
                && peer.arity == 1
                && peer.result == original_info.result
                && peer.registers.first() == original_info.registers.first())
            .then_some(FunctionId(i as u32))
        })
        .unwrap();

    image.sites[site].callee = Callee::CapturedIndirect {
        function: sibling,
        bound: 0,
    };
    let error = verify::module_with_formals(ir, &image).unwrap_err();
    assert!(
        error
            .message
            .contains("captured call producer identities or prefixes"),
        "{error:?}"
    );
    image.sites[site].callee = Callee::CapturedIndirect {
        function: original,
        bound: 0,
    };
    verify::module_with_formals(ir, &image).unwrap();
}

#[test]
fn vocatio_formals_startup_imports_reject_same_type_slot_and_foreign_hir() {
    let source =
        include_str!("../../../../tests/fixtures/transitus/vocatio-formals/startup-formal.flx");
    let syntax = crate::parser::parse(source).unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let startup_image = lower::islands(ir).unwrap();
    verify::module(ir, &startup_image).unwrap();
    let startup = VerifiedStartup::claim(ir, &startup_image).unwrap().unwrap();
    let mut image = ExecutableModule::admit_composed_actions(ir, &startup)
        .unwrap()
        .unwrap();
    verify::module_with_imported_formals(ir, &image, &startup).unwrap();
    // A complete image can use generic checked invocation without the
    // earlier finite imported-formal producer proof. Slot/source/epoch
    // integrity below remains mandatory under either verification policy.
    verify::module_with_startup(ir, &image, Some(&startup)).unwrap();
    assert!(image
        .sites
        .iter()
        .any(|site| site.callee == Callee::Indirect));
    assert_eq!(image.action_imports.len(), 3);

    let original = image.action_imports[0];
    let sibling = image.action_imports[2];
    assert_eq!(
        ir.program().node(original.body).ty,
        ir.program().node(sibling.body).ty
    );
    image.action_imports[0].body = sibling.body;
    assert!(verify::module_with_imported_formals(ir, &image, &startup)
        .unwrap_err()
        .message
        .contains("incorrect action startup import"));
    image.action_imports[0] = original;
    image.action_imports.swap(0, 1);
    assert!(verify::module_with_imported_formals(ir, &image, &startup).is_err());
    image.action_imports.swap(0, 1);
    verify::module_with_imported_formals(ir, &image, &startup).unwrap();

    // Both imported targets are legitimate members of the same certified
    // callable union, but are not interchangeable at an authored operand.
    let donor_loads: Vec<_> = ir
        .program()
        .arena
        .iter()
        .filter_map(|node| {
            let ExprKind::Call(Target::Symbol(_), args) = &node.kind else {
                return None;
            };
            args.get(1).copied()
        })
        .collect();
    assert_eq!(donor_loads.len(), 3);
    let first = image
        .code
        .iter()
        .position(|instruction| {
            instruction.source == donor_loads[0]
                && matches!(instruction.op, Instruction::Read { .. })
        })
        .unwrap();
    let alternate = image
        .code
        .iter()
        .find_map(|instruction| {
            if instruction.source == donor_loads[2] {
                if let Instruction::Read { binding, .. } = &instruction.op {
                    return Some(*binding);
                }
            }
            None
        })
        .unwrap();
    let original_read = image.code[first].op.clone();
    let Instruction::Read { dest, .. } = original_read else {
        unreachable!()
    };
    image.code[first].op = Instruction::Read {
        dest,
        binding: alternate,
    };
    assert!(verify::module_with_imported_formals(ir, &image, &startup).is_err());
    image.code[first].op = original_read;
    verify::module_with_imported_formals(ir, &image, &startup).unwrap();

    let foreign = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let error =
        verify::module_with_imported_formals(foreign.execution_ir(), &image, &startup).unwrap_err();
    assert!(error.message.contains("another HIR admission"), "{error:?}");
}

#[test]
fn vocatio_formals_startup_verified_closure_uses_generic_invocation() {
    let source =
        include_str!("../../../../tests/fixtures/transitus/vocatio-formals/startup-opaque.flx");
    let syntax = crate::parser::parse(source).unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let ir = prepared.execution_ir();
    let island = lower::islands(ir).unwrap();
    verify::module(ir, &island).unwrap();
    let startup = VerifiedStartup::claim(ir, &island).unwrap().unwrap();
    assert_eq!(startup.action_imports(ir).unwrap().len(), 1);
    let image = ExecutableModule::admit_composed_actions(ir, &startup)
        .unwrap()
        .unwrap();
    verify::module_with_startup(ir, &image, Some(&startup)).unwrap();
    assert!(image
        .sites
        .iter()
        .any(|site| site.callee == Callee::Indirect));
}
