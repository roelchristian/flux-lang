//! Predicate versus mask mode comes from checked types, never runtime tags.
use super::*;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FilterSite {
    pub(crate) origin: ExprId,
    pub(crate) mask: bool,
}
impl FilterSite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        let [predicate, collection] = call.operands() else {
            return None;
        };
        let collection = &source.node(*collection).ty;
        let item = match collection {
            Type::Seq(item) | Type::Table(item) => item,
            _ => return None,
        };
        let mask = match &source.node(*predicate).ty {
            Type::Fun(input, output)
                if equivalent_type(input, item) && **output == Type::Prim(Prim::B) =>
            {
                false
            }
            Type::Seq(element) if **element == Type::Prim(Prim::B) => true,
            _ => return None,
        };
        (call.operation() == CoreOp::Filter
            && call.lift().is_none()
            && source.node(origin).callee_type.is_none()
            && equivalent_type(collection, call.result()))
        .then_some(Self { origin, mask })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "keep(x:z):b := > x 0z\n!^ =>\n    ! print (?: &keep [1z])\n    ! print (?: &keep [2z])\n    ! print (?: [1b 0b] [1z 2z])\n";

    #[test]
    fn filter_protocol_rederives_predicate_mask_and_exact_type_equations() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let sites: Vec<_> = (0..source.arena.len())
            .filter_map(|index| FilterSite::admit(source, ExprId(index)))
            .collect();
        assert_eq!(sites.len(), 3);
        assert_eq!(sites.iter().filter(|site| site.mask).count(), 1);
        for site in sites {
            let origin = site.origin;
            let mut bad = source.clone();
            bad.arena[origin.0].ty = Type::Seq(Box::new(Type::Prim(Prim::B)));
            assert!(FilterSite::admit(&bad, origin).is_none());
            let mut bad = source.clone();
            bad.arena[origin.0].callee_type = Some(Type::Prim(Prim::Z));
            assert!(FilterSite::admit(&bad, origin).is_none());
            let mut bad = source.clone();
            bad.arena[origin.0].lift_mode = Some(LiftMode::Scalar);
            assert!(FilterSite::admit(&bad, origin).is_none());
            let mut bad = source.clone();
            let ExprKind::Call(_, operands) = &bad.node(origin).kind else {
                unreachable!()
            };
            let predicate = operands[0];
            bad.arena[predicate.0].ty = if site.mask {
                Type::Seq(Box::new(Type::Prim(Prim::Z)))
            } else {
                Type::Fun(Box::new(Type::Prim(Prim::Z)), Box::new(Type::Prim(Prim::Z)))
            };
            assert!(FilterSite::admit(&bad, origin).is_none());
            let mut bad = source.clone();
            let ExprKind::Call(target, _) = &mut bad.arena[origin.0].kind else {
                unreachable!()
            };
            *target = Target::Builtin(CoreOp::Map);
            assert!(FilterSite::admit(&bad, origin).is_none());
            let ExprKind::Call(target, operands) = &mut bad.arena[origin.0].kind else {
                unreachable!()
            };
            *target = Target::Builtin(CoreOp::Filter);
            operands.swap(0, 1);
            assert!(FilterSite::admit(&bad, origin).is_none());
        }
    }

    #[test]
    fn filter_verifier_rejects_mode_foreign_origin_window_evidence_and_return_forgeries() {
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
                if let Callee::Filter(proof) = site.callee {
                    Some((index, proof))
                } else {
                    None
                }
            })
            .collect();
        let first = sites[0].0;
        let original = sites[0].1;
        let foreign = sites
            .iter()
            .find(|(_, site)| site.origin != original.origin && site.mask == original.mask)
            .unwrap()
            .1;
        image.sites[first].callee = Callee::Filter(FilterSite {
            mask: !original.mask,
            ..original
        });
        assert!(verify::module(ir, &image).is_err());
        image.sites[first].callee = Callee::Filter(foreign);
        assert!(verify::module(ir, &image).is_err());
        image.sites[first].callee = Callee::Filter(original);
        let window = image.sites[first].operands;
        image.sites[first].operands.first.0 += 1;
        assert!(verify::module(ir, &image).is_err());
        image.sites[first].operands = window;
        let evidence = image.sites[first].evidence.take();
        assert!(verify::module(ir, &image).is_err());
        image.sites[first].evidence = evidence;
        let call = image
            .code
            .iter()
            .position(|instruction| {
                matches!(instruction.op,
            Instruction::Call { site, .. } if site.0 as usize == first)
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
    fn filter_eager_startup_requires_complete_invocation_capability_without_action_authority() {
        let syntax =
            crate::parser::parse("keep(x:z):b := > x 0z\nselected := ?: &keep [-1z 2z]\n").unwrap();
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
            .any(|site| matches!(site.callee, Callee::Filter(_))));
        image.complete_callables = false;
        assert!(verify::module(ir, &image).is_err());
    }
}
