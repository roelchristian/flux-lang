//! Boolean, mask and optional row selection use checked source protocols.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FilterMode {
    Predicate,
    Mask,
    DropNa,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FilterSite {
    pub(crate) origin: ExprId,
    pub(crate) mode: FilterMode,
}

impl FilterSite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId, strict: bool) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        let [predicate, collection] = call.operands() else {
            return None;
        };
        if call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || call.operation() == CoreOp::DropNa
                && (!strict
                    || !matches!(&source.node(origin).evidence,
                    Some(crate::core::operation::Operation::Builtin(name)) if name == "df.dropna"))
        {
            return None;
        }
        let mode = Self::checked_signature(
            call.operation(),
            &source.node(*predicate).ty,
            &source.node(*collection).ty,
            call.result(),
        )?;
        Some(Self { origin, mode })
    }

    pub(crate) fn checked_signature(
        operation: CoreOp,
        predicate: &Type,
        collection: &Type,
        result: &Type,
    ) -> Option<FilterMode> {
        if !equivalent_type(collection, result) {
            return None;
        }
        let mode = match (operation, collection, predicate) {
            (CoreOp::Filter, Type::Seq(item) | Type::Table(item), Type::Fun(input, output))
                if equivalent_type(input, item) && **output == Type::Prim(Prim::B) =>
            {
                FilterMode::Predicate
            }
            (CoreOp::Filter, Type::Seq(_) | Type::Table(_), Type::Seq(element))
                if **element == Type::Prim(Prim::B) =>
            {
                FilterMode::Mask
            }
            (CoreOp::DropNa, Type::Table(row), Type::Fun(input, output))
                if equivalent_type(input, row) && matches!(output.as_ref(), Type::Optional(_)) =>
            {
                FilterMode::DropNa
            }
            _ => return None,
        };
        Some(mode)
    }

    pub(crate) fn operation(self) -> CoreOp {
        match self.mode {
            FilterMode::Predicate | FilterMode::Mask => CoreOp::Filter,
            FilterMode::DropNa => CoreOp::DropNa,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "keep(x:z):b := > x 0z\n!^ =>\n    ! print (?: &keep [1z])\n    ! print (?: &keep [2z])\n    ! print (?: [1b 0b] [1z 2z])\n";

    #[test]
    fn dropna_requires_strict_ownership_and_an_optional_table_callback() {
        let syntax =
            crate::parser::parse("<< df\n!^ =>\n    ! print (df.dropna &.x #[.{x := ?1 2z}])")
                .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .find_map(|index| FilterSite::admit(source, ExprId(index), true))
            .unwrap();
        assert_eq!(site.mode, FilterMode::DropNa);
        assert!(FilterSite::admit(source, site.origin, false).is_none());

        let ExprKind::Call(_, args) = &source.node(site.origin).kind else {
            unreachable!()
        };
        let mut forged = source.clone();
        let Type::Fun(_, returned) = &mut forged.arena[args[0].0].ty else {
            unreachable!()
        };
        **returned = Type::Prim(Prim::B);
        assert!(FilterSite::admit(&forged, site.origin, true).is_none());

        let mut forged = source.clone();
        forged.arena[site.origin.0].ty = Type::Seq(Box::new(Type::Prim(Prim::Z)));
        assert!(FilterSite::admit(&forged, site.origin, true).is_none());

        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_strict_actions(ir).unwrap().unwrap();
        let call = image
            .sites
            .iter_mut()
            .find(|call| call.callee == Callee::Filter(site))
            .unwrap();
        call.callee = Callee::Filter(FilterSite {
            mode: FilterMode::Predicate,
            ..site
        });
        assert!(verify::module_with_local_streams(ir, &image).is_err());
    }

    #[test]
    fn filter_protocol_rederives_predicate_mask_and_exact_type_equations() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let sites: Vec<_> = (0..source.arena.len())
            .filter_map(|index| FilterSite::admit(source, ExprId(index), false))
            .collect();
        assert_eq!(sites.len(), 3);
        assert_eq!(
            sites
                .iter()
                .filter(|site| site.mode == FilterMode::Mask)
                .count(),
            1
        );
        for site in sites {
            let origin = site.origin;
            let mut bad = source.clone();
            bad.arena[origin.0].ty = Type::Seq(Box::new(Type::Prim(Prim::B)));
            assert!(FilterSite::admit(&bad, origin, false).is_none());
            let mut bad = source.clone();
            bad.arena[origin.0].callee_type = Some(Type::Prim(Prim::Z));
            assert!(FilterSite::admit(&bad, origin, false).is_none());
            let mut bad = source.clone();
            bad.arena[origin.0].lift_mode = Some(LiftMode::Scalar);
            assert!(FilterSite::admit(&bad, origin, false).is_none());
            let mut bad = source.clone();
            let ExprKind::Call(_, operands) = &bad.node(origin).kind else {
                unreachable!()
            };
            let predicate = operands[0];
            bad.arena[predicate.0].ty = if site.mode == FilterMode::Mask {
                Type::Seq(Box::new(Type::Prim(Prim::Z)))
            } else {
                Type::Fun(Box::new(Type::Prim(Prim::Z)), Box::new(Type::Prim(Prim::Z)))
            };
            assert!(FilterSite::admit(&bad, origin, false).is_none());
            let mut bad = source.clone();
            let ExprKind::Call(target, _) = &mut bad.arena[origin.0].kind else {
                unreachable!()
            };
            *target = Target::Builtin(CoreOp::Map);
            assert!(FilterSite::admit(&bad, origin, false).is_none());
            let ExprKind::Call(target, operands) = &mut bad.arena[origin.0].kind else {
                unreachable!()
            };
            *target = Target::Builtin(CoreOp::Filter);
            operands.swap(0, 1);
            assert!(FilterSite::admit(&bad, origin, false).is_none());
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
            .find(|(_, site)| site.origin != original.origin && site.mode == original.mode)
            .unwrap()
            .1;
        image.sites[first].callee = Callee::Filter(FilterSite {
            mode: FilterMode::Mask,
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
        image.code[call + 1].op = Instruction::Finish(Reg(u32::MAX));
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
