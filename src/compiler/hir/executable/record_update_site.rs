//! Typed callback-bearing record updates use a VM return continuation.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RecordUpdateSite {
    pub(crate) origin: ExprId,
    pub(crate) optional: bool,
}

impl RecordUpdateSite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let [lens, callback, row] = call.operands() else {
            return None;
        };
        let node = source.node(origin);
        let Some(crate::core::operation::Operation::Builtin(name)) = &node.evidence else {
            return None;
        };
        if call.lift().is_some()
            || node.callee_type.is_some()
            || crate::builtins::for_operation(call.operation())
                .is_none_or(|spec| name != spec.canonical)
        {
            return None;
        }
        let inputs = [
            &source.node(*lens).ty,
            &source.node(*callback).ty,
            &source.node(*row).ty,
        ];
        let optional = Self::checked_signature(source, call.operation(), &inputs, call.result())?;
        Some(Self { origin, optional })
    }

    pub(super) fn checked_signature(
        source: &HirProgram,
        operation: CoreOp,
        inputs: &[&Type; 3],
        result: &Type,
    ) -> Option<bool> {
        let optional = match operation {
            CoreOp::RecOver => false,
            CoreOp::RecOverSome => true,
            _ => return None,
        };
        let (root, _) = inputs[0].lens_parts()?;
        if !matches!(root, Type::Record(_)) && source.nominal_row(root).is_none() {
            return None;
        }
        super::super::validate::records::signature(
            source,
            operation,
            inputs,
            result,
            None,
            Span::default(),
        )
        .ok()?;
        Some(optional)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_update_verifier_rejects_forged_optional_mode_and_callback_type() {
        let parsed = crate::parser::parse(
            "<< rec\nincrement(x:z):z := + x 1z\n!^ =>\n    ! print (rec.over (rec.path &.value) &increment .{value := 7z})\n",
        ).unwrap();
        let prepared = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_strict_actions(ir).unwrap().unwrap();
        verify::module_with_local_streams(ir, &image).unwrap();
        let (slot, site) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(slot, call)| match call.callee {
                Callee::RecordUpdate(site) => Some((slot, site)),
                _ => None,
            })
            .unwrap();
        image.sites[slot].callee = Callee::RecordUpdate(RecordUpdateSite {
            optional: true,
            ..site
        });
        assert!(verify::module_with_local_streams(ir, &image).is_err());

        let mut source = prepared.hir().clone();
        let ExprKind::Call(_, args) = &source.node(site.origin).kind else {
            unreachable!()
        };
        let callback = args[1];
        let Type::Fun(_, output) = &mut source.arena[callback.0].ty else {
            unreachable!()
        };
        **output = Type::Prim(Prim::B);
        assert!(RecordUpdateSite::admit(&source, site.origin).is_none());
    }
}
