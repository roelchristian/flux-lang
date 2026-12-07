//! Checked stable sorting uses the ordinary VM callback continuation. The
//! source fixes the collection and selector protocol; complete-image coverage
//! and live callable evidence independently authorize each application.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SortSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl SortSite {
    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        lexical: Option<(&evidence_scope::EvidenceScopes, ExprId)>,
    ) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let [selector, collection] = call.operands() else {
            return None;
        };
        let operation = call.operation();
        if call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let selector = &source.node(*selector).ty;
        let Type::Fun(_, key) = selector else {
            return None;
        };
        if !scalar_evidence::structural_class_in(crate::types::Class::Ord, key, None, lexical) {
            return None;
        }
        Self::checked_signature(
            operation,
            selector,
            &source.node(*collection).ty,
            call.result(),
        )
        .then_some(Self { origin, operation })
    }

    pub(crate) fn checked_signature(
        operation: CoreOp,
        selector: &Type,
        collection: &Type,
        result: &Type,
    ) -> bool {
        let Type::Fun(input, key) = selector else {
            return false;
        };
        let item = match collection {
            Type::Seq(item) | Type::Table(item) => item.as_ref(),
            _ => return false,
        };
        equivalent_type(input, item)
            && match operation {
                CoreOp::SortAsc | CoreOp::SortDesc => equivalent_type(collection, result),
                CoreOp::ArrayGrade => {
                    matches!(collection, Type::Seq(_))
                        && matches!(result, Type::Seq(index) if **index == Type::Prim(Prim::N))
                        && scalar_evidence::structural_class(crate::types::Class::Ord, key, None)
                }
                _ => false,
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_sort_protocol_checks_collection_selector_result_and_operation() {
        let syntax = crate::parser::parse(
            "key(x:z):z := -: x\n!^ =>\n    ! print (>: &key [1z 2z])\n    ! print (<: &key [2z 1z])\n",
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.execution_ir().program();
        let sites: Vec<_> = (0..source.arena.len())
            .filter_map(|id| SortSite::admit(source, ExprId(id), None))
            .collect();
        assert_eq!(sites.len(), 2);
        assert_ne!(sites[0].operation, sites[1].operation);
        for site in sites {
            let mut forged = source.clone();
            forged.arena[site.origin.0].ty = Type::Prim(Prim::Z);
            assert!(SortSite::admit(&forged, site.origin, None).is_none());
            let mut forged = source.clone();
            let ExprKind::Call(target, operands) = &mut forged.arena[site.origin.0].kind else {
                panic!("sort call");
            };
            *target = Target::Builtin(CoreOp::Map);
            operands.swap(0, 1);
            assert!(SortSite::admit(&forged, site.origin, None).is_none());
        }
    }

    #[test]
    fn stable_sort_rejects_foreign_source_direction_operand_and_return_claims() {
        let syntax = crate::parser::parse(
            "key(x:z):z := -: x\n!^ =>\n    ! print (>: &key [1z 2z])\n    ! print (<: &key [2z 1z])\n",
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let admit = || {
            ExecutableModule::admit_actions(ir)
                .unwrap()
                .expect("sort callbacks belong to the complete action image")
        };
        let original = admit();
        verify::module(ir, &original).unwrap();
        let sites: Vec<_> = original
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, site)| match site.callee {
                Callee::Sort(proof) => Some((index, proof)),
                _ => None,
            })
            .collect();
        let [(first, lhs), (_, rhs)] = sites.as_slice() else {
            panic!("two independent source sorts");
        };
        let mut forged = admit();
        forged.sites[*first].callee = Callee::Sort(*rhs);
        assert!(verify::module(ir, &forged).is_err());
        let mut forged = admit();
        forged.sites[*first].callee = Callee::Sort(SortSite {
            operation: rhs.operation,
            ..*lhs
        });
        assert!(verify::module(ir, &forged).is_err());
        let mut forged = admit();
        forged.sites[*first].operands.first.0 += 1;
        assert!(verify::module(ir, &forged).is_err());
        let mut forged = admit();
        let at = forged
            .code
            .iter()
            .position(
                |loc| matches!(loc.op, Instruction::Call { site, .. } if site.0 as usize == *first),
            )
            .unwrap();
        forged.code[at + 1].op = Instruction::Finish(Reg(u32::MAX));
        assert!(verify::module(ir, &forged).is_err());
    }
}
