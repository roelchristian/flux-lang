//! Exact structural packaging of independently verified symbolic tables for
//! the ordinary console renderer.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct PassivePrints {
    retained: HashSet<ExprId>,
    rejected_reads: HashSet<ExprId>,
}

impl PassivePrints {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&Definition],
    ) -> Self {
        let stored = table_layouts::monomorphic_bindings(source, definitions);
        let certified = |origin| scopes.passive_print_leaf(origin, &source.node(origin).ty);
        let mut packages: HashMap<ExprId, Vec<ExprId>> = HashMap::new();
        let mut printed = Vec::new();
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            if let ExprKind::Call(Target::Builtin(CoreOp::IoPrint), operands) = &node.kind {
                if let [operand] = operands.as_slice() {
                    if ContextSite::leaf_source(source, origin)
                        && (certified(*operand) || packages.contains_key(operand))
                    {
                        printed.push(*operand);
                    }
                }
                continue;
            }
            if certified(origin) {
                continue;
            }
            let Some(children) = checked_children(source, bindings, &stored, origin) else {
                continue;
            };
            let mut contains_table = false;
            let checked = children.iter().all(|&child| {
                let contains = certified(child) || packages.contains_key(&child);
                contains_table |= contains;
                contains || scopes.passive_print_sibling(child, source.node(child))
            });
            if checked && contains_table && generic_value_template(&node.ty) {
                packages.insert(origin, children);
            }
        }

        let mut result = Self::default();
        while let Some(origin) = printed.pop() {
            if let Some(children) = packages.get(&origin) {
                if result.retained.insert(origin) {
                    printed.extend(
                        children
                            .iter()
                            .copied()
                            .filter(|child| packages.contains_key(child) || certified(*child)),
                    );
                }
            } else if certified(origin) {
                result.retained.insert(origin);
            }
        }
        if packages.is_empty() {
            return result;
        }
        // A second read of a retained package cannot borrow its print proof.
        for (index, node) in source.arena.iter().enumerate() {
            if let ExprKind::Load(symbol) = node.kind {
                let origin = ExprId(index);
                if !result.retains(origin)
                    && bindings
                        .immutable_value(symbol)
                        .is_some_and(|body| packages.contains_key(&body) && result.retains(body))
                {
                    result.rejected_reads.insert(origin);
                }
            }
        }
        result
    }

    pub(super) fn retains(&self, origin: ExprId) -> bool {
        self.retained.contains(&origin)
    }

    pub(super) fn rejects_read(&self, origin: ExprId) -> bool {
        self.rejected_reads.contains(&origin)
    }
}

fn checked_children(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    stored: &HashSet<ExprId>,
    origin: ExprId,
) -> Option<Vec<ExprId>> {
    let node = source.node(origin);
    if node.lift_mode.is_some()
        || node.callee_type.is_some()
        || node.table_schema.is_some()
        || node.evidence.is_some()
        || node.ty.find_map(Type::variable_id).is_none()
    {
        return None;
    }
    match (&node.kind, &node.ty) {
        (ExprKind::Tuple(items), Type::Tuple(types))
            if items.len() == types.len()
                && items
                    .iter()
                    .zip(types)
                    .all(|(&item, ty)| source.node(item).ty == *ty) =>
        {
            Some(items.clone())
        }
        (ExprKind::Sequence(items), Type::Seq(ty))
            if items
                .iter()
                .all(|&item| equivalent_type(&source.node(item).ty, ty)) =>
        {
            Some(items.clone())
        }
        (ExprKind::Record(fields), Type::Record(row))
            if row.tail.is_none() && fields.len() == row.fields.len() =>
        {
            let mut labels = HashSet::new();
            fields
                .iter()
                .map(|(label, child)| {
                    let (_, ty) = row.fields.iter().find(|(name, _)| name == label.as_ref())?;
                    (labels.insert(label) && equivalent_type(&source.node(*child).ty, ty))
                        .then_some(*child)
                })
                .collect()
        }
        (ExprKind::Load(symbol), Type::Tuple(_) | Type::Record(_) | Type::Seq(_)) => {
            let body = bindings.immutable_value(*symbol)?;
            (body.0 < origin.0 && stored.contains(&body) && source.node(body).ty == node.ty)
                .then(|| vec![body])
        }
        _ => None,
    }
}
