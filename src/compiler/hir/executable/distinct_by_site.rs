//! Source-bound selection of the first row for each checked key.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DistinctBySite {
    pub(crate) origin: ExprId,
}

impl DistinctBySite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        let [key, rows] = call.operands() else {
            return None;
        };
        let rows = &source.node(*rows).ty;
        let item = match rows {
            Type::Seq(item) | Type::Table(item) => item,
            _ => return None,
        };
        let Type::Fun(input, key) = &source.node(*key).ty else {
            return None;
        };
        (call.operation() == CoreOp::DistinctBy
            && call.lift().is_none()
            && source.node(origin).callee_type.is_none()
            && matches!(&source.node(origin).evidence,
                Some(crate::core::operation::Operation::Builtin(name)) if name == "df.distinctby")
            && equivalent_type(input, item)
            && equivalent_type(rows, call.result())
            && super::super::kernel_call::closed_structural_equality(key))
        .then_some(Self { origin })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_by_requires_checked_key_equality_and_unchanged_collection() {
        let syntax =
            crate::parser::parse("!^ =>\n    ! print (=.[.id] [.{id := 1z} .{id := 2z}])").unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .find_map(|id| DistinctBySite::admit(source, ExprId(id)))
            .unwrap();
        let ExprKind::Call(_, operands) = &source.node(site.origin).kind else {
            unreachable!()
        };
        let mut forged = source.clone();
        let Type::Fun(_, key) = &mut forged.arena[operands[0].0].ty else {
            unreachable!()
        };
        **key = Type::Action(Box::new(Type::Prim(Prim::Unit)));
        assert!(DistinctBySite::admit(&forged, site.origin).is_none());

        let mut forged = source.clone();
        forged.arena[site.origin.0].ty = Type::Seq(Box::new(Type::Prim(Prim::S)));
        assert!(DistinctBySite::admit(&forged, site.origin).is_none());
    }
}
