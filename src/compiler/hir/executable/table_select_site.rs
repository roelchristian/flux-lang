//! Eager table projection owns the callback and its checked output layout.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TableSelectSite {
    pub(crate) origin: ExprId,
}

impl TableSelectSite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        let [callback, table] = call.operands() else {
            return None;
        };
        let node = source.node(origin);
        let layout = source.instance_schema(call.result())?;
        (call.operation() == CoreOp::TableSelect
            && call.lift().is_none()
            && node.callee_type.is_none()
            && matches!(&node.evidence, Some(crate::core::operation::Operation::Builtin(name))
                if name == "df.select")
            && Self::checked_signature(
                &source.node(*callback).ty,
                &source.node(*table).ty,
                call.result(),
            )
            && call.schema() == Some(&layout))
        .then_some(Self { origin })
    }

    /// The call owner also checks the output layout against the result type.
    pub(super) fn checked_signature(callback: &Type, table: &Type, result: &Type) -> bool {
        matches!((callback, table, result),
            (Type::Fun(input, output), Type::Table(row), Type::Table(mapped))
                if equivalent_type(input, row) && equivalent_type(output, mapped))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_select_rejects_a_forged_callback_or_layout() {
        let syntax = crate::parser::parse(
            "<< df\nproject(row:.{x:z}):.{copy:z} := .{copy := .x row}\n!^ =>\n    ! print (df.select &project #[.{x := 1z}])",
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .find_map(|index| TableSelectSite::admit(source, ExprId(index)))
            .unwrap();
        let ExprKind::Call(_, args) = &source.node(site.origin).kind else {
            unreachable!()
        };
        let mut forged = source.clone();
        forged.arena[site.origin.0].table_schema = None;
        assert!(TableSelectSite::admit(&forged, site.origin).is_none());

        let mut forged = source.clone();
        let Type::Fun(_, result) = &mut forged.arena[args[0].0].ty else {
            unreachable!()
        };
        **result = Type::Prim(Prim::Z);
        assert!(TableSelectSite::admit(&forged, site.origin).is_none());
    }
}
