//! Source equations for the keyed joins. The site grants a typed
//! key protocol, never ownership inferred from a sampled selector producer.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct JoinSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl JoinSite {
    pub(super) fn supports(operation: CoreOp, allow_asof: bool) -> bool {
        matches!(
            operation,
            CoreOp::InnerJoin
                | CoreOp::LeftJoin
                | CoreOp::RightJoin
                | CoreOp::FullJoin
                | CoreOp::SemiJoin
                | CoreOp::AntiJoin
        ) || allow_asof && operation == CoreOp::AsofJoin
    }

    pub(super) fn arity(self) -> usize {
        if self.operation == CoreOp::AsofJoin {
            6
        } else {
            4
        }
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        let [left_key, right_key, rest @ ..] = call.operands() else {
            return None;
        };
        let (left, right, tolerance) = match (operation, rest) {
            (CoreOp::AsofJoin, [direction, tolerance, left, right])
                if source.node(*direction).ty == Type::Prim(Prim::Z)
                    && call.source_operation_matches(ir) =>
            {
                let Type::Optional(tolerance) = &source.node(*tolerance).ty else {
                    return None;
                };
                (left, right, Some(tolerance))
            }
            (op, [left, right]) if op != CoreOp::AsofJoin => (left, right, None),
            _ => return None,
        };
        let (
            Type::Fun(left_in, left_out),
            Type::Fun(right_in, right_out),
            Type::Table(left),
            Type::Table(right),
            Type::Table(result),
        ) = (
            &source.node(*left_key).ty,
            &source.node(*right_key).ty,
            &source.node(*left).ty,
            &source.node(*right).ty,
            call.result(),
        )
        else {
            return None;
        };
        if !Self::supports(operation, true)
            || call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || !equivalent_type(left_in, left)
            || !equivalent_type(right_in, right)
            || !equivalent_type(left_out, right_out)
            || tolerance.is_some_and(|tolerance| {
                !matches!(
                    left_out.as_ref(),
                    Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R)
                ) || !equivalent_type(left_out, tolerance)
            })
        {
            return None;
        }
        let row = if matches!(operation, CoreOp::SemiJoin | CoreOp::AntiJoin) {
            left.as_ref().clone()
        } else {
            let left = if matches!(operation, CoreOp::RightJoin | CoreOp::FullJoin) {
                Type::Optional(left.clone())
            } else {
                left.as_ref().clone()
            };
            let right = if matches!(
                operation,
                CoreOp::LeftJoin | CoreOp::FullJoin | CoreOp::AsofJoin
            ) {
                Type::Optional(right.clone())
            } else {
                right.as_ref().clone()
            };
            Type::Tuple(vec![left, right])
        };
        if !equivalent_type(result, &row) {
            return None;
        }
        if !matches!(operation, CoreOp::SemiJoin | CoreOp::AntiJoin)
            && call.schema() != source.instance_schema(call.result()).as_ref()
        {
            return None;
        }
        Some(Self { origin, operation })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "<< df\nkey(row:.{id:z}):z := .id row\n!^ =>\n    left := #[.{id := 1z}]\n    right := #[.{id := 1z}]\n    ! print (df.semi &key &key left right)\n    ! print (df.anti &key &key left right)\n    ! print (*= &key &key left right)\n";

    #[test]
    fn asof_sites_recheck_the_control_types_and_exact_join_mode() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/asof-joins.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = prepared.hir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .expect("eager as-of calls belong to the complete startup image");
        let (index, site) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, call)| match call.callee {
                Callee::Join(site) if site.operation == CoreOp::AsofJoin => Some((index, site)),
                _ => None,
            })
            .unwrap();
        let ExprKind::Call(_, operands) = &source.node(site.origin).kind else {
            unreachable!()
        };
        for (operand, ty) in [
            (operands[2], Type::Prim(Prim::N)),
            (operands[3], Type::Optional(Box::new(Type::Prim(Prim::Q)))),
        ] {
            let mut forged = source.clone();
            forged.arena[operand.0].ty = ty;
            assert!(JoinSite::admit(&forged, site.origin).is_none());
        }
        verify::module(ir, &image).unwrap();
        image.sites[index].callee = Callee::Join(JoinSite {
            operation: CoreOp::LeftJoin,
            ..site
        });
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn general_equijoin_protocol_rechecks_key_row_result_and_schema_equations() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let sites: Vec<_> = (0..source.arena.len())
            .filter_map(|index| JoinSite::admit(source, ExprId(index)))
            .collect();
        assert_eq!(sites.len(), 3);
        let site = sites
            .iter()
            .find(|site| site.operation == CoreOp::InnerJoin)
            .unwrap();
        let mut bad = source.clone();
        bad.arena[site.origin.0].table_schema = Some(std::rc::Rc::new(
            super::super::super::TableSchema::Named(Vec::new()),
        ));
        assert!(JoinSite::admit(&bad, site.origin).is_none());
        let mut bad = source.clone();
        bad.arena[site.origin.0].ty = Type::Table(Box::new(Type::Record(crate::types::Row {
            fields: Vec::new(),
            tail: None,
        })));
        assert!(JoinSite::admit(&bad, site.origin).is_none());
        let mut bad = source.clone();
        bad.arena[site.origin.0].callee_type = Some(Type::Prim(Prim::Z));
        assert!(JoinSite::admit(&bad, site.origin).is_none());
        let mut bad = source.clone();
        let ExprKind::Call(_, operands) = &mut bad.arena[site.origin.0].kind else {
            unreachable!()
        };
        operands.swap(0, 2);
        assert!(JoinSite::admit(&bad, site.origin).is_none());
    }

    #[test]
    fn general_equijoin_verifier_rejects_same_type_modes_foreign_sites_windows_and_returns() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_actions(ir).unwrap().unwrap();
        verify::module(ir, &image).unwrap();
        let sites: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, call)| {
                if let Callee::Join(site) = call.callee {
                    Some((index, site))
                } else {
                    None
                }
            })
            .collect();
        let (first, original) = sites[0];
        assert_eq!(original.operation, CoreOp::SemiJoin);
        let (_, foreign) = sites[1];
        assert_eq!(foreign.operation, CoreOp::AntiJoin);
        for forged in [
            foreign,
            JoinSite {
                operation: CoreOp::AntiJoin,
                ..original
            },
        ] {
            image.sites[first].callee = Callee::Join(forged);
            assert!(verify::module(ir, &image).is_err());
        }
        image.sites[first].callee = Callee::Join(original);
        let window = image.sites[first].operands;
        image.sites[first].operands.first.0 += 1;
        assert!(verify::module(ir, &image).is_err());
        image.sites[first].operands = window;
        let evidence = image.sites[first].evidence.take();
        assert!(verify::module(ir, &image).is_err());
        image.sites[first].evidence = evidence;
        let at = image
            .code
            .iter()
            .position(|instruction| {
                matches!(
                    instruction.op, Instruction::Call { site, .. } if site.0 as usize == first
                )
            })
            .unwrap();
        let caller = image
            .functions
            .iter()
            .position(|owner| owner.start.0 as usize <= at && at < owner.end.0 as usize)
            .unwrap();
        let caller = FunctionId(caller as u32);
        let at = Pc(at as u32);
        assert!(image
            .demand_return_site(caller, at, Callee::Join(original))
            .is_some());
        assert!(image
            .demand_return_site(caller, at, Callee::Join(foreign))
            .is_none());
        assert!(image
            .demand_return_site(FunctionId(u32::MAX), at, Callee::Join(original))
            .is_none());
        let finish = image.code[at.0 as usize + 1].clone();
        image.code[at.0 as usize + 1].source = foreign.origin;
        assert!(verify::module(ir, &image).is_err());
        assert!(image
            .demand_return_site(caller, at, Callee::Join(original))
            .is_none());
        image.code[at.0 as usize + 1] = finish;
        verify::module(ir, &image).unwrap();
    }

    #[test]
    fn general_equijoin_eager_calls_require_the_independent_complete_universe() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/join-callable-forms.flx"
        ))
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
            .any(|site| matches!(site.callee, Callee::Join(_))));
        image.complete_callables = false;
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn general_equijoin_record_equivalence_never_binds_variables_or_renames_labels() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/join-record-declarations.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .find_map(|index| JoinSite::admit(source, ExprId(index)))
            .unwrap();
        let ExprKind::Call(_, operands) = &source.node(site.origin).kind else {
            unreachable!()
        };
        let right_key = operands[1];
        for changed in [Type::Prim(Prim::B), Type::Var(900_001)] {
            let mut bad = source.clone();
            let Type::Fun(_, output) = &mut bad.arena[right_key.0].ty else {
                unreachable!()
            };
            let Type::Record(row) = output.as_mut() else {
                unreachable!()
            };
            row.fields
                .iter_mut()
                .find(|(name, _)| name == "first")
                .unwrap()
                .1 = changed;
            assert!(JoinSite::admit(&bad, site.origin).is_none());
        }
        let mut bad = source.clone();
        let Type::Fun(_, output) = &mut bad.arena[right_key.0].ty else {
            unreachable!()
        };
        let Type::Record(row) = output.as_mut() else {
            unreachable!()
        };
        row.fields
            .iter_mut()
            .find(|(name, _)| name == "first")
            .unwrap()
            .0 = "different".to_owned();
        assert!(JoinSite::admit(&bad, site.origin).is_none());
    }
}
