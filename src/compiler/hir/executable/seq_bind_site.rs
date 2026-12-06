//! Strict sequence binding is one ordinary callback protocol. Its source
//! equations establish the sequence/flatten contract; complete image coverage
//! separately grants execution of live authored callable values.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SeqBindSite {
    pub(crate) origin: ExprId,
}

impl SeqBindSite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        let [callback, collection] = call.operands() else {
            return None;
        };
        (call.operation() == CoreOp::SeqBind
            && call.lift().is_none()
            && source.node(origin).callee_type.is_none()
            && Self::checked_signature(
                &source.node(*callback).ty,
                &source.node(*collection).ty,
                call.result(),
            ))
        .then_some(Self { origin })
    }

    pub(super) fn checked_signature(callback: &Type, source: &Type, result: &Type) -> bool {
        matches!((callback, source, result),
            (Type::Fun(input, mapped), Type::Seq(item), Type::Seq(output))
                if matches!(mapped.as_ref(), Type::Seq(mapped)
                    if equivalent_type(input, item) && equivalent_type(mapped, output)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "expand(x:z):[z] := [x x]\n!^ =>\n    ! print (@>> &expand [1z])\n    ! print (@>> &expand [2z])\n";

    #[test]
    fn sequence_bind_protocol_checks_exact_source_and_flatten_type_equations() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let sites: Vec<_> = (0..source.arena.len())
            .filter_map(|index| SeqBindSite::admit(source, ExprId(index)))
            .collect();
        assert_eq!(sites.len(), 2);
        let origin = sites[0].origin;
        let mut bad = source.clone();
        bad.arena[origin.0].ty = Type::Seq(Box::new(Type::Prim(Prim::B)));
        assert!(SeqBindSite::admit(&bad, origin).is_none());
        let mut bad = source.clone();
        bad.arena[origin.0].callee_type = Some(Type::Prim(Prim::Z));
        assert!(SeqBindSite::admit(&bad, origin).is_none());
        let mut bad = source.clone();
        bad.arena[origin.0].lift_mode = Some(LiftMode::Scalar);
        assert!(SeqBindSite::admit(&bad, origin).is_none());
        let mut bad = source.clone();
        let ExprKind::Call(target, operands) = &mut bad.arena[origin.0].kind else {
            unreachable!()
        };
        *target = Target::Builtin(CoreOp::Map);
        operands.swap(0, 1);
        assert!(SeqBindSite::admit(&bad, origin).is_none());
    }

    #[test]
    fn sequence_bind_verifier_rejects_foreign_origin_window_return_and_evidence() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_actions(ir).unwrap().unwrap();
        verify::module(ir, &image).unwrap();
        let sites: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, site)| {
                if let Callee::SeqBind(proof) = site.callee {
                    Some((index, proof))
                } else {
                    None
                }
            })
            .collect();
        let [(first, original), (_, foreign)] = sites.as_slice() else {
            panic!("two bind sites")
        };
        image.sites[*first].callee = Callee::SeqBind(*foreign);
        assert!(verify::module(ir, &image).is_err());
        image.sites[*first].callee = Callee::SeqBind(*original);
        let window = image.sites[*first].operands;
        image.sites[*first].operands.first.0 += 1;
        assert!(verify::module(ir, &image).is_err());
        image.sites[*first].operands = window;
        let evidence = image.sites[*first].evidence.take();
        assert!(verify::module(ir, &image).is_err());
        image.sites[*first].evidence = evidence;
        let call = image
            .code
            .iter()
            .position(|instruction| {
                matches!(
                    instruction.op, Instruction::Call { site, .. } if site.0 as usize == *first
                )
            })
            .unwrap();
        let finish = image.code[call + 1].clone();
        image.code[call + 1].source = foreign.origin;
        assert!(verify::module(ir, &image).is_err());
        image.code[call + 1] = finish.clone();
        image.code[call + 1].op = Instruction::Finish(Reg(u16::MAX));
        assert!(verify::module(ir, &image).is_err());
        image.code[call + 1] = finish;
        verify::module(ir, &image).unwrap();
    }

    #[test]
    fn sequence_bind_eager_startup_requires_complete_invocation_capability() {
        let syntax =
            crate::parser::parse("expand(x:z):[z] := [x x]\nflat := @>> &expand [1z 2z]\n")
                .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        assert!(image.entry.is_none());
        assert!(!image.general_actions());
        assert!(image
            .sites
            .iter()
            .any(|site| matches!(site.callee, Callee::SeqBind(_))));
        image.complete_callables = false;
        assert!(verify::module(ir, &image).is_err());
    }
}
