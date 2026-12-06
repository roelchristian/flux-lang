//! Source-bound selection of the first row for each checked key.
use super::*;
use crate::types::Class;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DistinctBySite {
    pub(crate) origin: ExprId,
}

impl DistinctBySite {
    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        owner: Option<Origin>,
        lexical: Option<(&evidence_scope::EvidenceScopes, ExprId)>,
    ) -> Option<Self> {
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
            && scalar_evidence::structural_class_in(
                Class::Hash,
                key,
                owner.and_then(|owner| owner.definition(source)),
                lexical,
            ))
        .then_some(Self { origin })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_by_requires_checked_hash_key_and_unchanged_collection() {
        let syntax =
            crate::parser::parse("!^ =>\n    ! print (=.[.id] [.{id := 1z} .{id := 2z}])").unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .find_map(|id| DistinctBySite::admit(source, ExprId(id), None, None))
            .unwrap();
        let ExprKind::Call(_, operands) = &source.node(site.origin).kind else {
            unreachable!()
        };
        let mut forged = source.clone();
        let Type::Fun(_, key) = &mut forged.arena[operands[0].0].ty else {
            unreachable!()
        };
        **key = Type::Action(Box::new(Type::Prim(Prim::Unit)));
        assert!(DistinctBySite::admit(&forged, site.origin, None, None).is_none());

        let mut forged = source.clone();
        forged.arena[site.origin.0].ty = Type::Seq(Box::new(Type::Prim(Prim::S)));
        assert!(DistinctBySite::admit(&forged, site.origin, None, None).is_none());
    }
}
