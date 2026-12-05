//! Source-bound selection of the first row for each checked key.
use super::*;
use crate::types::{Capabilities, Class};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DistinctBySite {
    pub(crate) origin: ExprId,
}

impl DistinctBySite {
    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        owner: Option<Origin>,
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
            && checked_hash_key(key, owner.and_then(|owner| owner.definition(source))))
        .then_some(Self { origin })
    }
}

pub(super) fn checked_hash_key(key: &Type, definition: Option<&Definition>) -> bool {
    if !crate::types::admissible_owned_type(key) {
        return false;
    }
    let mut requirements = Vec::new();
    Capabilities::default()
        .obligations(Class::Hash, key, &mut requirements)
        .is_ok()
        && requirements.iter().all(|required| {
            definition.is_some_and(|def| {
                scalar_evidence::definition(def)
                    && def.scheme.constraints.iter().any(|constraint| {
                        constraint.ty == required.ty && constraint.class.entails(required.class)
                    })
            })
        })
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
            .find_map(|id| DistinctBySite::admit(source, ExprId(id), None))
            .unwrap();
        let ExprKind::Call(_, operands) = &source.node(site.origin).kind else {
            unreachable!()
        };
        let mut forged = source.clone();
        let Type::Fun(_, key) = &mut forged.arena[operands[0].0].ty else {
            unreachable!()
        };
        **key = Type::Action(Box::new(Type::Prim(Prim::Unit)));
        assert!(DistinctBySite::admit(&forged, site.origin, None).is_none());

        let mut forged = source.clone();
        forged.arena[site.origin.0].ty = Type::Seq(Box::new(Type::Prim(Prim::S)));
        assert!(DistinctBySite::admit(&forged, site.origin, None).is_none());
    }
}
