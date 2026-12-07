//! Exact structural packaging and field selection for independently verified
//! symbolic tables used by passive readers or the console renderer.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy)]
enum Layout {
    Package(ExprId),
    Table(TableValueKind),
}

struct Value {
    layout: Layout,
    inputs: Vec<ExprId>,
}

#[derive(Default)]
pub(super) struct Packages(HashMap<ExprId, Value>);

#[derive(Default)]
pub(super) struct PassiveTableUses {
    retained: HashSet<ExprId>,
    rejected_reads: HashSet<ExprId>,
    projected: HashMap<ExprId, TableValueKind>,
}

impl Packages {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&Definition],
    ) -> Self {
        let stored = table_layouts::monomorphic_bindings(source, definitions);
        let certified = |origin| scopes.passive_table_leaf(origin, &source.node(origin).ty);
        let mut packages = Self::default();
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            if certified(origin) {
                continue;
            }
            if let Some(value) = packages.transferred(source, bindings, scopes, &stored, origin) {
                packages.0.insert(origin, value);
                continue;
            }
            let Some(children) = checked_children(source, origin) else {
                continue;
            };
            let mut contains_table = false;
            let checked = children.iter().all(|&child| {
                let contains = certified(child) || packages.0.contains_key(&child);
                contains_table |= contains;
                contains || scopes.passive_table_sibling(child, source.node(child))
            });
            if checked && contains_table && generic_value_template(&node.ty) {
                packages.0.insert(
                    origin,
                    Value {
                        layout: Layout::Package(origin),
                        inputs: children,
                    },
                );
            }
        }
        packages
    }

    fn transferred(
        &self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        stored: &HashSet<ExprId>,
        origin: ExprId,
    ) -> Option<Value> {
        let node = source.node(origin);
        if node.lift_mode.is_some() || node.callee_type.is_some() {
            return None;
        }
        let (input, layout) = match &node.kind {
            ExprKind::Load(symbol) => {
                let input = bindings.immutable_value(*symbol)?;
                if input.0 >= origin.0
                    || !stored.contains(&input)
                    || source.node(input).ty != node.ty
                    || node.evidence.is_some()
                {
                    return None;
                }
                (input, self.0.get(&input)?.layout)
            }
            ExprKind::Call(Target::Projection(field), operands) => {
                let &[input] = operands.as_slice() else {
                    return None;
                };
                let Layout::Package(authored) = self.0.get(&input)?.layout else {
                    return None;
                };
                let selected = authored_member(source, authored, field)?;
                if !matches!(&node.evidence, Some(Operation::Builtin(name))
                    if name.strip_prefix('.') == Some(field.as_ref()))
                    || !equivalent_type(&source.node(selected).ty, &node.ty)
                    || structural_projection(
                        Some(source),
                        &source.node(input).ty,
                        field,
                        &node.ty,
                        true,
                    )
                    .is_none()
                {
                    return None;
                }
                let layout = self
                    .0
                    .get(&selected)
                    .map(|value| value.layout)
                    .or_else(|| {
                        scopes
                            .passive_table_leaf(selected, &source.node(selected).ty)
                            .then(|| scopes.verified_table_layout(selected))
                            .flatten()
                            .map(Layout::Table)
                    })?;
                (input, layout)
            }
            _ => return None,
        };
        (node.table_schema == source.instance_schema(&node.ty)).then(|| Value {
            layout,
            inputs: vec![input],
        })
    }

    pub(super) fn table_kind(&self, origin: ExprId) -> Option<TableValueKind> {
        match self.0.get(&origin)?.layout {
            Layout::Package(_) => None,
            Layout::Table(kind) => Some(kind),
        }
    }

    pub(super) fn authorize(
        &self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
    ) -> PassiveTableUses {
        let certified = |origin| scopes.passive_table_leaf(origin, &source.node(origin).ty);
        let can_retain = |origin| certified(origin) || self.0.contains_key(&origin);
        let mut pending = Vec::new();
        let mut checked_readers = HashSet::new();
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            if let ExprKind::Call(Target::Builtin(CoreOp::IoPrint), operands) = &node.kind {
                if let [operand] = operands.as_slice() {
                    if ContextSite::leaf_source(source, origin) && can_retain(*operand) {
                        pending.push(*operand);
                    }
                }
            }
            if let Some(kind) = self.table_kind(origin) {
                if let Some(parent) = scopes.parents[index].map(ExprId) {
                    if table_layouts::passive_observation(source, bindings, parent, origin, kind)
                        || scopes.projected_query_source(source, parent, origin)
                    {
                        pending.push(origin);
                    }
                    if checked_readers.insert(parent) {
                        let projected = |id| self.table_kind(id).is_some();
                        pending.extend(
                            scopes
                                .projected_read_only_arguments(source, bindings, parent, projected)
                                .into_iter()
                                .filter(|&argument| projected(argument)),
                        );
                    }
                }
            }
        }
        let mut result = PassiveTableUses::default();
        while let Some(origin) = pending.pop() {
            if !result.retained.insert(origin) {
                continue;
            }
            if let Some(value) = self.0.get(&origin) {
                if let Layout::Table(kind) = value.layout {
                    result.projected.insert(origin, kind);
                }
                pending.extend(
                    value
                        .inputs
                        .iter()
                        .copied()
                        .filter(|&input| can_retain(input)),
                );
            }
        }
        // Every use of an admitted package or of its symbolic table must
        // have a passive consumer or be part of a checked transfer to one.
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            let reads_claimed_value = matches!(node.kind, ExprKind::Load(symbol)
                if bindings.immutable_value(symbol).is_some_and(|body|
                    self.0.contains_key(&body) && result.retains(body)));
            if !result.retains(origin) && (self.table_kind(origin).is_some() || reads_claimed_value)
            {
                result.rejected_reads.insert(origin);
            }
        }
        result
    }
}

impl PassiveTableUses {
    pub(super) fn retains(&self, origin: ExprId) -> bool {
        self.retained.contains(&origin)
    }

    pub(super) fn rejects_read(&self, origin: ExprId) -> bool {
        self.rejected_reads.contains(&origin)
    }

    pub(super) fn table_kind(&self, origin: ExprId) -> Option<TableValueKind> {
        self.projected.get(&origin).copied()
    }
}

fn authored_member(source: &HirProgram, owner: ExprId, field: &str) -> Option<ExprId> {
    match &source.node(owner).kind {
        ExprKind::Tuple(items) => items
            .get(field.parse::<usize>().ok()?.checked_sub(1)?)
            .copied(),
        ExprKind::Record(fields) => fields
            .iter()
            .find_map(|(name, value)| (name.as_ref() == field).then_some(*value)),
        _ => None,
    }
}

fn checked_children(source: &HirProgram, origin: ExprId) -> Option<Vec<ExprId>> {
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
        _ => None,
    }
}
