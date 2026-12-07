//! Authorize the metadata reader on an independently checked query producer.
//! Explain keeps the ordinary leaf call and never acquires a demand ticket.
use super::*;

impl EmptyQueries {
    pub(super) fn record_explanation(
        &mut self,
        ir: ExecutionIr<'_>,
        bindings: &captura::CapturaBindings,
        origin: ExprId,
    ) {
        let source = ir.program();
        let node = source.node(origin);
        if self.values.is_empty()
            || node.ty != Type::Prim(Prim::S)
            || node.lift_mode.is_some()
            || node.callee_type.is_some()
            || node.table_schema.is_some()
        {
            return;
        }
        let (operand, reference) = match &node.kind {
            ExprKind::Call(Target::Builtin(CoreOp::QueryExplain), args) => {
                let [operand] = args.as_slice() else {
                    return;
                };
                if !ir
                    .kernel_call(origin)
                    .is_some_and(|call| call.source_operation_matches(ir))
                {
                    return;
                }
                (*operand, None)
            }
            ExprKind::Call(Target::Builtin(CoreOp::Apply), _) => {
                let Some(checked) =
                    native_callable::checked_unary_core_reference(source, bindings, origin)
                else {
                    return;
                };
                if checked.operation != CoreOp::QueryExplain {
                    return;
                }
                (checked.operand, Some(checked.reference))
            }
            _ => return,
        };
        if !self.values.contains_key(&operand) || !fixed_query_in(source, &source.node(operand).ty)
        {
            return;
        }
        self.explanations.insert(origin, operand);
        if let Some(reference) = reference {
            self.references.insert(reference, CoreOp::QueryExplain);
            self.applications
                .insert(origin, EmptyQueryApplication::Explain { reference });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explanation_uses_a_leaf_and_checks_its_first_class_reference() {
        let syntax = crate::parser::parse(
            r#"<< df
<< query
empty(unit:()):#.{key:z,hole:?~t} := #[]
!^ =>
    inspect := &query.explain
    alias := inspect
    ! print (df.explain (query.from (empty ())))
    ! print (@ alias (query.from (empty ())))
    ! print (@ &query.explain (query.from (empty ())))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified Explain");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        assert!(image.sites.iter().any(|site| {
            matches!(site.callee, Callee::Native(kernel)
                if kernel.operation == CoreOp::QueryExplain
                    && kernel.family == crate::hir::KernelFamily::Leaf)
                && site.empty_query_application.is_none()
        }));
        let indirect: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(slot, site)| {
                let EmptyQueryApplication::Explain { reference } = site.empty_query_application?
                else {
                    return None;
                };
                assert_eq!(site.callee, Callee::Indirect);
                Some((slot, reference))
            })
            .collect();
        let &[(slot, first), (_, second)] = indirect.as_slice() else {
            panic!("two independently checked Explain references");
        };
        assert_ne!(first, second);
        image.sites[slot].empty_query_application =
            Some(EmptyQueryApplication::Explain { reference: second });
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());
    }
}
