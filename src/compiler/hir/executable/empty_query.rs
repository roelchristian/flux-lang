//! Exact unary source plans over a certified empty table.
use super::*;
use std::collections::{HashMap, HashSet};

mod staged_mapper;
mod tuple_limit;
pub(crate) use staged_mapper::EmptyQueryMapperApplication;
pub(crate) use tuple_limit::EmptyQueryTupleLimit;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmptyQueryPlan {
    pub(crate) source: ExprId,
    pub(crate) depth: usize,
    pub(crate) last_callback: Option<ExprId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmptyQueryCallbackStage {
    pub(crate) origin: ExprId,
    pub(crate) depth: usize,
    pub(crate) mapper: EmptyQueryMapper,
    pub(crate) source: EmptyQueryCallbackSource,
    pub(crate) previous: Option<ExprId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EmptyQueryCallbackSource {
    Direct,
    Staged { prefix: ExprId, reference: ExprId },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EmptyQueryMapper {
    User(ExprId),
    Projection(ExprId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EmptyQueryApplication {
    Source(ExprId),
    Run(ExprId, EmptyQueryPlan),
    Limit { reference: ExprId, prefix: ExprId },
    TupleLimit(EmptyQueryTupleLimit),
    MapperPrefix(EmptyQueryMapperApplication),
    Mapper(EmptyQueryMapperApplication),
}

impl EmptyQueryApplication {
    pub(crate) fn reference(self) -> (ExprId, CoreOp) {
        match self {
            Self::Source(reference) => (reference, CoreOp::QueryFrom),
            Self::Run(reference, _) => (reference, CoreOp::QueryMaterialize),
            Self::Limit { reference, .. } => (reference, CoreOp::QueryLimit),
            Self::TupleLimit(proof) => (proof.reference, CoreOp::QueryLimit),
            Self::MapperPrefix(proof) | Self::Mapper(proof) => (proof.reference, proof.operation),
        }
    }
}

struct QueryStage {
    input: ExprId,
    kind: QueryStageKind,
}

#[derive(Clone, Copy)]
enum QueryStageKind {
    Limit,
    StagedLimit(NativePrefixSite),
    TupleLimit(EmptyQueryTupleLimit),
    Callback {
        operation: CoreOp,
        mapper: EmptyQueryMapper,
        reference: ExprId,
        application: Option<EmptyQueryMapperApplication>,
    },
}

#[derive(Default)]
pub(super) struct EmptyQueries {
    constructors: HashMap<ExprId, CoreOp>,
    terminals: HashMap<ExprId, EmptyQueryPlan>,
    applications: HashMap<ExprId, EmptyQueryApplication>,
    references: HashSet<ExprId>,
    limit_references: HashSet<ExprId>,
    limit_prefixes: HashMap<ExprId, NativePrefixSite>,
    mapper_operators: HashSet<ExprId>,
    callback_references: HashSet<ExprId>,
    callback_uses: HashMap<ExprId, ExprId>,
    callback_links: Vec<EmptyQueryCallbackStage>,
    reference_values: HashSet<ExprId>,
    values: HashMap<ExprId, EmptyQueryPlan>,
    tables: HashSet<ExprId>,
    profiles: HashSet<ExprId>,
    rejected: HashSet<ExprId>,
}

impl EmptyQueries {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&Definition],
        verified_empty: impl Fn(ExprId) -> bool,
    ) -> Self {
        let ir = ExecutionIr::from_prepared(source);
        let mut result = Self::default();
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            let reference = match &node.kind {
                ExprKind::Call(Target::Builtin(CoreOp::QueryFrom), args) => {
                    let [table] = args.as_slice() else {
                        continue;
                    };
                    if !verified_empty(*table) || !admits_source(ir, origin, *table) {
                        continue;
                    }
                    result.constructors.insert(origin, CoreOp::QueryFrom);
                    None
                }
                ExprKind::Call(Target::Builtin(CoreOp::Apply), _) => {
                    let Some(checked) = source_reference(source, bindings, origin) else {
                        continue;
                    };
                    if !verified_empty(checked.operand) {
                        continue;
                    }
                    Some(checked.reference)
                }
                _ => continue,
            };
            if let Some(reference) = reference {
                result.references.insert(reference);
                result
                    .applications
                    .insert(origin, EmptyQueryApplication::Source(reference));
            }
            result.values.insert(
                origin,
                EmptyQueryPlan {
                    source: origin,
                    depth: 1,
                    last_callback: None,
                },
            );
        }
        if result.values.is_empty() {
            return result;
        }
        let mut stages = HashMap::new();
        for (index, node) in source.arena.iter().enumerate() {
            if !fixed_query(&node.ty) {
                continue;
            }
            let origin = ExprId(index);
            let stage = limit_input(ir, origin)
                .map(|input| QueryStage {
                    input,
                    kind: QueryStageKind::Limit,
                })
                .or_else(|| staged_limit(source, bindings, origin))
                .or_else(|| {
                    let proof = tuple_limit::admit(source, bindings, origin)?;
                    Some(QueryStage {
                        input: proof.input,
                        kind: QueryStageKind::TupleLimit(proof),
                    })
                })
                .or_else(|| callback_stage(ir, bindings, origin))
                .or_else(|| {
                    let candidate = staged_mapper::admit(ir, bindings, origin)?;
                    let proof = candidate.application;
                    if scopes.native_template(proof.reference)
                        || scopes.native_prefix_site(proof.prefix).is_some()
                    {
                        return None;
                    }
                    Some(QueryStage {
                        input: candidate.input,
                        kind: QueryStageKind::Callback {
                            operation: proof.operation,
                            mapper: proof.mapper,
                            reference: candidate.mapper_reference,
                            application: Some(proof),
                        },
                    })
                });
            if let Some(stage) = stage {
                stages.insert(origin, stage);
            }
        }
        let mut traced = HashSet::new();
        for (index, node) in source.arena.iter().enumerate() {
            if !fixed_query(&node.ty) {
                continue;
            }
            let origin = ExprId(index);
            trace(
                source,
                bindings,
                origin,
                &mut result.values,
                &mut traced,
                &stages,
            );
            if let Some(plan) = result.values.get(&origin).copied() {
                if let Some(stage) = stages.get(&origin) {
                    match stage.kind {
                        QueryStageKind::Limit => {
                            result.constructors.insert(origin, CoreOp::QueryLimit);
                        }
                        QueryStageKind::StagedLimit(prefix) => {
                            result.limit_references.insert(prefix.template);
                            result.limit_prefixes.insert(prefix.origin, prefix);
                            result.applications.insert(
                                origin,
                                EmptyQueryApplication::Limit {
                                    reference: prefix.template,
                                    prefix: prefix.origin,
                                },
                            );
                        }
                        QueryStageKind::TupleLimit(proof) => {
                            result.limit_references.insert(proof.reference);
                            result.reference_values.insert(proof.bundle);
                            result
                                .applications
                                .insert(origin, EmptyQueryApplication::TupleLimit(proof));
                        }
                        QueryStageKind::Callback {
                            operation,
                            reference,
                            mapper,
                            application,
                        } => {
                            let (use_at, callback_source) = if let Some(proof) = application {
                                result.references.insert(proof.reference);
                                result.mapper_operators.insert(proof.reference);
                                result.applications.insert(
                                    proof.prefix,
                                    EmptyQueryApplication::MapperPrefix(proof),
                                );
                                result
                                    .applications
                                    .insert(origin, EmptyQueryApplication::Mapper(proof));
                                (
                                    proof.prefix,
                                    EmptyQueryCallbackSource::Staged {
                                        prefix: proof.prefix,
                                        reference: proof.reference,
                                    },
                                )
                            } else {
                                result.constructors.insert(origin, operation);
                                (origin, EmptyQueryCallbackSource::Direct)
                            };
                            result.callback_references.insert(reference);
                            result.callback_uses.insert(use_at, reference);
                            result.callback_links.push(EmptyQueryCallbackStage {
                                origin,
                                depth: plan.depth,
                                mapper,
                                source: callback_source,
                                previous: result.values[&stage.input].last_callback,
                            });
                        }
                    }
                }
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            if let ExprKind::Call(
                Target::Builtin(operation @ (CoreOp::QueryMaterialize | CoreOp::QueryProfile)),
                args,
            ) = &node.kind
            {
                let [operand] = args.as_slice() else {
                    continue;
                };
                let Some(query) = result.values.get(operand).copied() else {
                    continue;
                };
                if QuerySite::admit_generic(source, origin).is_none()
                    || !ir
                        .kernel_call(origin)
                        .is_some_and(|call| call.source_operation_matches(ir))
                    || node.table_schema != source.instance_schema(&node.ty)
                {
                    continue;
                }
                result.terminals.insert(origin, query);
                if *operation == CoreOp::QueryProfile {
                    if node.ty.find_map(Type::variable_id).is_some() {
                        result.profiles.insert(origin);
                    }
                    continue;
                }
            } else {
                let Some(checked) = run_reference(source, bindings, origin) else {
                    continue;
                };
                let Some(query) = result.values.get(&checked.operand).copied() else {
                    continue;
                };
                result.references.insert(checked.reference);
                result
                    .applications
                    .insert(origin, EmptyQueryApplication::Run(checked.reference, query));
            }
            if node.ty.find_map(Type::variable_id).is_some() {
                result.tables.insert(origin);
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            if matches!(node.ty, Type::Record(_))
                && reaches(source, bindings, ExprId(index), &result.profiles).is_some()
            {
                result.profiles.insert(ExprId(index));
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            if let ExprKind::Call(Target::Projection(label), args) = &node.kind {
                if let [profile] = args.as_slice() {
                    let origin = ExprId(index);
                    if label.as_ref() == "table"
                        && result.profiles.contains(profile)
                        && checked_profile_projection(source, origin, *profile)
                    {
                        result.tables.insert(origin);
                    }
                }
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            if matches!(node.ty, Type::Table(_))
                && reaches(source, bindings, ExprId(index), &result.tables).is_some()
            {
                result.tables.insert(ExprId(index));
            }
        }
        let stored = table_layouts::monomorphic_bindings(source, definitions);
        for &origin in result.values.keys() {
            let exact_terminal = scopes.parents[origin.0].is_some_and(|parent| {
                let direct = result.terminals.contains_key(&ExprId(parent));
                let reference = matches!(result.applications.get(&ExprId(parent)), Some(EmptyQueryApplication::Run(..)));
                (direct || reference)
                    && matches!(&source.arena[parent].kind, ExprKind::Call(_, args) if args.last() == Some(&origin))
            });
            let exact_stage = scopes.parents[origin.0].is_some_and(|parent| {
                let parent = ExprId(parent);
                result.values.contains_key(&parent)
                    && stages
                        .get(&parent)
                        .is_some_and(|stage| stage.input == origin)
            });
            let exact_tuple = scopes.parents[origin.0].is_some_and(|bundle| {
                scopes.parents[bundle].is_some_and(|parent| {
                    matches!(result.applications.get(&ExprId(parent)),
                        Some(EmptyQueryApplication::TupleLimit(proof))
                            if proof.bundle == ExprId(bundle) && proof.input == origin)
                })
            });
            if !stored.contains(&origin) && !exact_terminal && !exact_stage && !exact_tuple {
                result.rejected.insert(origin);
            }
        }
        for &origin in &result.profiles {
            let projected = scopes.parents[origin.0]
                .is_some_and(|parent| checked_profile_projection(source, ExprId(parent), origin));
            if !stored.contains(&origin) && !projected {
                result.rejected.insert(origin);
            }
        }
        for &origin in &result.tables {
            if !stored.contains(&origin)
                && scopes.parents[origin.0].is_some_and(|parent| {
                    !table_layouts::passive_observation(
                        source,
                        bindings,
                        ExprId(parent),
                        origin,
                        TableValueKind::Empty,
                    )
                })
            {
                result.rejected.insert(origin);
            }
        }
        result.check_reference_uses(source, bindings, scopes, definitions, &stored);
        result
    }

    fn check_reference_uses(
        &mut self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&Definition],
        monomorphic: &HashSet<ExprId>,
    ) {
        if self.references.is_empty()
            && self.limit_references.is_empty()
            && self.callback_references.is_empty()
        {
            return;
        }
        let stored: HashSet<_> = definitions
            .iter()
            .filter_map(|def| {
                (def.formals.is_empty()
                    && def.scheme.row_lacks.is_empty()
                    && def.scheme.constraints.is_empty())
                .then_some(def.body)
            })
            .collect();
        for (index, node) in source.arena.iter().enumerate() {
            if !matches!(node.ty, Type::Fun(..)) || node.ty.find_map(Type::variable_id).is_none() {
                continue;
            }
            let origin = ExprId(index);
            let mut reference = origin;
            for _ in 0..32 {
                let unary_reference = self.references.contains(&reference);
                let limit_reference = self.limit_references.contains(&reference);
                let limit_prefix = self.limit_prefixes.contains_key(&reference);
                let callback_reference = self.callback_references.contains(&reference);
                let mapper_prefix = matches!(
                    self.applications.get(&reference),
                    Some(EmptyQueryApplication::MapperPrefix(_))
                );
                if unary_reference
                    || limit_reference
                    || limit_prefix
                    || callback_reference
                    || mapper_prefix
                {
                    self.reference_values.insert(origin);
                    let applied = scopes.parents[index].is_some_and(|parent| {
                        let ExprKind::Call(_, args) = &source.arena[parent].kind else {
                            return false;
                        };
                        let parent = ExprId(parent);
                        if callback_reference {
                            let mapper = match self.applications.get(&parent) {
                                Some(EmptyQueryApplication::MapperPrefix(proof)) => {
                                    Some(proof.mapper_operand)
                                }
                                _ => args.first().copied(),
                            };
                            return self.callback_uses.get(&parent) == Some(&reference)
                                && mapper == Some(origin);
                        }
                        if args.first() != Some(&origin) {
                            return false;
                        }
                        if mapper_prefix {
                            return matches!(self.applications.get(&parent),
                                Some(EmptyQueryApplication::Mapper(proof))
                                    if proof.prefix == reference);
                        }
                        if limit_reference {
                            return self
                                .limit_prefixes
                                .get(&parent)
                                .is_some_and(|site| site.template == reference)
                                || matches!(self.applications.get(&parent),
                                    Some(EmptyQueryApplication::TupleLimit(proof))
                                        if proof.reference == reference);
                        }
                        let Some(application) = self.applications.get(&parent) else {
                            return false;
                        };
                        match application {
                            EmptyQueryApplication::Limit { prefix, .. } => {
                                limit_prefix && *prefix == reference
                            }
                            _ => unary_reference && application.reference().0 == reference,
                        }
                    });
                    let stored = if limit_prefix || mapper_prefix {
                        monomorphic
                    } else {
                        &stored
                    };
                    // Keep existing abstract and residual prefix lanes where
                    // this proof happens to reuse their stamped values.
                    let legacy = limit_reference && scopes.native_template(reference)
                        || limit_prefix && scopes.native_prefix_site(reference).is_some()
                        || (callback_reference || self.mapper_operators.contains(&reference))
                            && scopes.witnessed_native_operand(origin, &node.ty);
                    if !stored.contains(&origin) && !applied && !legacy {
                        self.rejected.insert(origin);
                    }
                    break;
                }
                let ExprKind::Load(symbol) = source.node(reference).kind else {
                    break;
                };
                let Some(value) = bindings.immutable_value(symbol) else {
                    break;
                };
                reference = value;
            }
        }
    }

    pub(super) fn application(&self, origin: ExprId) -> Option<EmptyQueryApplication> {
        self.applications.get(&origin).copied()
    }

    pub(super) fn reference(&self, origin: ExprId) -> bool {
        self.references.contains(&origin)
    }

    pub(super) fn limit_reference(&self, origin: ExprId) -> bool {
        self.limit_references.contains(&origin)
    }

    pub(super) fn limit_prefix(&self, origin: ExprId) -> Option<NativePrefixSite> {
        self.limit_prefixes.get(&origin).copied()
    }

    pub(super) fn retains_reference(&self, origin: ExprId) -> bool {
        self.reference_values.contains(&origin)
    }

    pub(super) fn constructor(&self, origin: ExprId) -> Option<CoreOp> {
        self.constructors.get(&origin).copied()
    }

    pub(super) fn terminal(&self, origin: ExprId) -> Option<EmptyQueryPlan> {
        self.terminals.get(&origin).copied()
    }

    pub(super) fn callback_links(&self) -> &[EmptyQueryCallbackStage] {
        &self.callback_links
    }

    pub(super) fn retains_query(&self, origin: ExprId) -> bool {
        self.values.contains_key(&origin)
    }

    pub(super) fn retains_table(&self, origin: ExprId) -> bool {
        self.tables.contains(&origin)
    }

    pub(super) fn retains_profile(&self, origin: ExprId) -> bool {
        self.profiles.contains(&origin)
    }

    pub(super) fn rejects(&self, origin: ExprId) -> bool {
        self.rejected.contains(&origin)
    }
}

fn symbolic_query(ty: &Type) -> bool {
    ty.query_row().is_some() && ty.find_map(Type::variable_id).is_some() && !has_residual_row(ty)
}

fn fixed_query(ty: &Type) -> bool {
    ty.query_row().is_some_and(|row| {
        table_row_type(row)
            && !has_residual_row(row)
            && match row {
                Type::Record(row) => {
                    row.fields
                        .iter()
                        .map(|(label, _)| label)
                        .collect::<HashSet<_>>()
                        .len()
                        == row.fields.len()
                }
                Type::Tuple(_) => true,
                _ => false,
            }
    })
}

fn trace(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
    proved: &mut HashMap<ExprId, EmptyQueryPlan>,
    traced: &mut HashSet<ExprId>,
    stages: &HashMap<ExprId, QueryStage>,
) {
    let mut path = Vec::new();
    let mut plan = loop {
        if let Some(plan) = proved.get(&origin).copied() {
            break plan;
        }
        // A failed path or a cycle cannot reach a certified source.
        if !traced.insert(origin) {
            return;
        }
        path.push(origin);
        if let Some(stage) = stages.get(&origin) {
            origin = stage.input;
        } else if let Some(value) = alias_input(source, bindings, origin) {
            origin = value;
        } else {
            return;
        }
    };
    // Each immutable alias shares the same proof. Only a stage extends it.
    for origin in path.into_iter().rev() {
        if let Some(stage) = stages.get(&origin) {
            let Some(depth) = plan.depth.checked_add(1) else {
                return;
            };
            plan.depth = depth;
            if matches!(stage.kind, QueryStageKind::Callback { .. }) {
                plan.last_callback = Some(origin);
            }
        }
        proved.insert(origin, plan);
    }
}

fn checked_profile_projection(source: &HirProgram, origin: ExprId, profile: ExprId) -> bool {
    let node = source.node(origin);
    let ExprKind::Call(Target::Projection(label), args) = &node.kind else {
        return false;
    };
    args.as_slice() == [profile]
        && matches!(label.as_ref(), "plan" | "rows" | "work" | "table")
        && node.lift_mode.is_none()
        && node.callee_type.is_none()
        && node.table_schema == source.instance_schema(&node.ty)
        && structural_projection(
            Some(source),
            &source.node(profile).ty,
            label,
            &node.ty,
            true,
        )
        .is_some()
}

fn alias_input(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<ExprId> {
    let node = source.node(origin);
    let ExprKind::Load(symbol) = node.kind else {
        return None;
    };
    let next = bindings.immutable_value(symbol)?;
    equivalent_type(&node.ty, &source.node(next).ty).then_some(next)
}

fn reaches(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
    proved: &HashSet<ExprId>,
) -> Option<ExprId> {
    for _ in 0..32 {
        if proved.contains(&origin) {
            return Some(origin);
        }
        origin = alias_input(source, bindings, origin)?;
    }
    None
}

pub(super) fn admits_source_operand(
    ir: ExecutionIr<'_>,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
    table: ExprId,
) -> bool {
    admits_source(ir, origin, table)
        || source_reference(ir.program(), bindings, origin)
            .is_some_and(|checked| checked.operand == table)
}

fn source_reference<'a>(
    source: &'a HirProgram,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<native_callable::UnaryCoreReference<'a>> {
    let checked = native_callable::checked_unary_core_reference(source, bindings, origin)?;
    let Type::Table(row) = checked.input else {
        return None;
    };
    (checked.operation == CoreOp::QueryFrom
        && symbolic_query(checked.output)
        && checked
            .output
            .query_row()
            .is_some_and(|output| equivalent_type(row, output)))
    .then_some(checked)
}

fn run_reference<'a>(
    source: &'a HirProgram,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<native_callable::UnaryCoreReference<'a>> {
    let checked = native_callable::checked_unary_core_reference(source, bindings, origin)?;
    let Type::Table(row) = checked.output else {
        return None;
    };
    (checked.operation == CoreOp::QueryMaterialize
        && fixed_query(checked.input)
        && checked
            .input
            .query_row()
            .is_some_and(|input| equivalent_type(input, row)))
    .then_some(checked)
}

fn admits_source(ir: ExecutionIr<'_>, origin: ExprId, table: ExprId) -> bool {
    let Some(call) = ir.kernel_call(origin) else {
        return false;
    };
    let node = ir.program().node(origin);
    let Type::Table(row) = &ir.program().node(table).ty else {
        return false;
    };
    call.operation() == CoreOp::QueryFrom
        && call.operands() == [table]
        && call.lift().is_none()
        && node.callee_type.is_none()
        && call.source_operation_matches(ir)
        && symbolic_query(&node.ty)
        && node
            .ty
            .query_row()
            .is_some_and(|output| equivalent_type(row, output))
        && node
            .table_schema
            .as_ref()
            .is_none_or(|layout| ir.program().instance_schema(&node.ty).as_ref() == Some(layout))
}

fn limit_input(ir: ExecutionIr<'_>, origin: ExprId) -> Option<ExprId> {
    let call = ir.kernel_call(origin)?;
    let [count, child] = call.operands() else {
        return None;
    };
    let source = ir.program();
    let node = source.node(origin);
    (call.operation() == CoreOp::QueryLimit
        && call.lift().is_none()
        && node.callee_type.is_none()
        && call.source_operation_matches(ir)
        && fixed_query(&node.ty)
        && source.node(*count).ty == Type::Prim(Prim::N)
        && equivalent_type(&source.node(*child).ty, call.result())
        && node.table_schema == source.instance_schema(&node.ty))
    .then_some(*child)
}

fn staged_limit(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<QueryStage> {
    let node = source.node(origin);
    let ExprKind::Call(Target::Builtin(CoreOp::Apply), args) = &node.kind else {
        return None;
    };
    let &[mut prefix, input] = args.as_slice() else {
        return None;
    };
    let signature = &source.node(prefix).ty;
    let Type::Fun(plan, output) = signature else {
        return None;
    };
    if node.lift_mode.is_some()
        || node.callee_type.is_some()
        || !matches!(&node.evidence, Some(Operation::Builtin(name)) if name == "@")
        || !equivalent_type(plan, &source.node(input).ty)
        || !equivalent_type(plan, output)
        || !equivalent_type(output, &node.ty)
        || node.table_schema != source.instance_schema(&node.ty)
    {
        return None;
    }

    for _ in 0..32 {
        let candidate = source.node(prefix);
        if let ExprKind::Load(symbol) = candidate.kind {
            let value = bindings.immutable_value(symbol)?;
            if !signature_instance_in(Some(source), &source.node(value).ty, &candidate.ty) {
                return None;
            }
            prefix = value;
            continue;
        }
        let checked = native_callable::checked_unary_core_reference(source, bindings, prefix)?;
        let Type::Fun(before, after) = checked.output else {
            return None;
        };
        return (checked.operation == CoreOp::QueryLimit
            && *checked.input == Type::Prim(Prim::N)
            && before.query_row().is_some()
            && equivalent_type(before, after)
            && signature_instance_in(Some(source), checked.output, signature))
        .then_some(QueryStage {
            input,
            kind: QueryStageKind::StagedLimit(NativePrefixSite {
                origin: prefix,
                template: checked.reference,
                operation: CoreOp::QueryLimit,
                bound: 0,
                width: 1,
                predicate: None,
            }),
        });
    }
    None
}

fn callback_signature(ir: ExecutionIr<'_>, origin: ExprId) -> Option<(CoreOp, ExprId, ExprId)> {
    let call = ir.kernel_call(origin)?;
    let operation = call.operation();
    let [callback, child] = call.operands() else {
        return None;
    };
    let source = ir.program();
    let input = &source.node(*child).ty;
    let node = source.node(origin);
    let Type::Fun(parameter, result) = &source.node(*callback).ty else {
        return None;
    };
    if !fixed_query(input)
        || !fixed_query(&node.ty)
        || call.lift().is_some()
        || node.callee_type.is_some()
        || !call.source_operation_matches(ir)
        || node.table_schema.is_none()
        || node.table_schema != source.instance_schema(&node.ty)
        || !control_types_match(parameter, input.query_row()?, true)
    {
        return None;
    }
    let output = node.ty.query_row()?;
    match operation {
        CoreOp::QuerySelect if control_types_match(result, output, true) => {}
        CoreOp::QueryFilter
            if **result == Type::Prim(Prim::B) && control_types_match(parameter, output, true) => {}
        _ => return None,
    }
    Some((operation, *callback, *child))
}

fn callback_stage(
    ir: ExecutionIr<'_>,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<QueryStage> {
    let (operation, operand, input) = callback_signature(ir, origin)?;
    let (reference, mapper) = checked_mapper(ir.program(), bindings, operand)?;
    Some(QueryStage {
        input,
        kind: QueryStageKind::Callback {
            operation,
            mapper,
            reference,
            application: None,
        },
    })
}

fn checked_mapper(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
) -> Option<(ExprId, EmptyQueryMapper)> {
    let actual = &source.node(origin).ty;
    for _ in 0..32 {
        let node = source.node(origin);
        if node.lift_mode.is_some()
            || node.callee_type.is_some()
            || node.table_schema.is_some()
            || node.evidence.is_some()
            || has_residual_row(&node.ty)
            || node.ty.find_map(Type::constructor_variable_id).is_some()
            || !signature_instance_in(Some(source), &node.ty, actual)
        {
            return None;
        }
        match &node.kind {
            ExprKind::Load(symbol) => origin = bindings.immutable_value(*symbol)?,
            ExprKind::Reference(Target::Projection(_)) => {
                return map_site::leaf_reference(source, origin, true, None, None)
                    .then_some((origin, EmptyQueryMapper::Projection(origin)));
            }
            ExprKind::Closure { .. } | ExprKind::Reference(Target::Symbol(_)) => {
                let flow = bindings.flow(source, origin)?;
                let descriptor = source.callable_descriptor(flow.body)?;
                return (flow.arity == 1
                    && flow.bound == 0
                    && descriptor.shape_contract.is_none()
                    && signature_instance_in(Some(source), &descriptor.declared, &node.ty)
                    && signature_instance_in(Some(source), &descriptor.declared, actual))
                .then_some((origin, EmptyQueryMapper::User(flow.body)));
            }
            _ => return None,
        }
    }
    None
}

pub(super) fn constructor_kernel(
    ir: ExecutionIr<'_>,
    origin: ExprId,
    operation: CoreOp,
) -> Option<super::super::NativeKernelSite> {
    let valid = match operation {
        CoreOp::QueryFrom => {
            let call = ir.kernel_call(origin)?;
            let [table] = call.operands() else {
                return None;
            };
            admits_source(ir, origin, *table)
        }
        CoreOp::QueryLimit => limit_input(ir, origin).is_some(),
        CoreOp::QuerySelect | CoreOp::QueryFilter => {
            callback_signature(ir, origin).is_some_and(|(actual, ..)| actual == operation)
        }
        _ => false,
    };
    valid.then_some(super::super::NativeKernelSite {
        origin,
        operation,
        family: super::super::KernelFamily::DeferredConstructor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    #[test]
    fn callback_free_query_proves_every_stage_in_a_long_limit_chain() {
        let mut source = r#"<< query
empty(unit:()):#.{id:z,cell:~a} := #[]
plan0 := query.from (empty ())
"#
        .to_owned();
        for index in 1..=32 {
            writeln!(
                &mut source,
                "plan{index} := query.limit 1n plan{}",
                index - 1
            )
            .unwrap();
        }
        source.push_str("resolved := query.run plan32\n!^ =>\n    ! print (# resolved)\n");
        let syntax = crate::parser::parse(&source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .expect("verified finite query source and limit chain");
        assert!(image.sites.iter().any(|call| matches!(
            call.callee,
            Callee::Query(QuerySite {
                empty_plan: Some(EmptyQueryPlan { depth: 33, .. }),
                ..
            })
        )));
        verify::module(ir, &image).unwrap();
    }

    #[test]
    fn first_class_empty_query_checks_the_reference_and_source_on_the_exact_application() {
        let syntax = crate::parser::parse(
            r#"<< df
<< query
empty(unit:()):#.{id:z,cell:~a} := #[]
from := &query.from
run := &query.run
plan := @ from (empty ())
resolved := @ run (query.limit 2n plan)
!^ =>
    ! print (df.schema resolved)
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .expect("verified first-class query applications");
        let (call, reference, proof) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, call)| match call.empty_query_application? {
                EmptyQueryApplication::Run(reference, proof) => Some((index, reference, proof)),
                EmptyQueryApplication::Source(_)
                | EmptyQueryApplication::Limit { .. }
                | EmptyQueryApplication::TupleLimit(_)
                | EmptyQueryApplication::MapperPrefix(_)
                | EmptyQueryApplication::Mapper(_) => None,
            })
            .unwrap();
        assert_eq!(proof.depth, 2);
        image.sites[call].empty_query_application =
            Some(EmptyQueryApplication::Run(proof.source, proof));
        assert!(verify::module(ir, &image).is_err());
        image.sites[call].empty_query_application = Some(EmptyQueryApplication::Run(
            reference,
            EmptyQueryPlan {
                source: reference,
                ..proof
            },
        ));
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn staged_empty_query_limit_requires_its_exact_prefix() {
        let syntax = crate::parser::parse(
            r#"<< df
<< query
empty(unit:()):#.{id:z,cell:~a} := #[]
!^ =>
    limit := &query.limit
    first := @ limit 2n
    other := @ limit 4n
    source := query.from (empty ())
    ! print (df.schema (query.run (@ first source)))
    ! print (df.schema (query.run (@ other source)))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image =
            lower::actions_with_seeded_choices(ir).expect("verified staged empty Limit");
        let limits: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, call)| match call.empty_query_application? {
                EmptyQueryApplication::Limit { reference, prefix } => {
                    Some((index, reference, prefix))
                }
                _ => None,
            })
            .collect();
        let &[(call, reference, prefix), (_, other_reference, other_prefix)] = limits.as_slice()
        else {
            panic!("expected two certified Limit applications");
        };
        assert_eq!(reference, other_reference);
        assert_ne!(prefix, other_prefix);
        assert!(image.sites.iter().any(|call| matches!(call.callee,
            Callee::NativePrefix(site) if site.origin == prefix && site.template == reference
                && site.operation == CoreOp::QueryLimit && site.bound == 0 && site.width == 1)));
        verify::module_with_seeded_choices(ir, &image).unwrap();
        image.sites[call].empty_query_application = Some(EmptyQueryApplication::Limit {
            reference,
            prefix: other_prefix,
        });
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());
    }

    #[test]
    fn empty_query_run_requires_its_exact_source_and_callback_stage() {
        let source = r#"<< df
<< query
empty(unit:()):#.{id:z,cell:~a} := #[]
!^ =>
    ! print "before"
    ! print (df.schema (query.run (query.limit 1n (query.from (empty ())))))
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image =
            lower::actions_with_seeded_choices(ir).expect("verified callback-free empty source");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let terminal = image
            .sites
            .iter_mut()
            .find(|call| matches!(call.callee, Callee::Query(site) if site.empty_plan.is_some()))
            .unwrap();
        let Callee::Query(site) = terminal.callee else {
            unreachable!("the selected call has a query terminal");
        };
        let plan = site.empty_plan.unwrap();
        assert_eq!(plan.depth, 2);
        terminal.callee = Callee::Query(QuerySite {
            empty_plan: Some(EmptyQueryPlan { depth: 1, ..plan }),
            ..site
        });
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());

        let callback = source.replace(
            "query.run (query.limit 1n (query.from (empty ())))",
            "query.run (query.select (\\row -> .{key := .id row}) (query.limit 1n (query.from (empty ()))))",
        );
        let syntax = crate::parser::parse(&callback).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified zero-row Select");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let terminal = image
            .sites
            .iter()
            .position(
                |call| matches!(call.callee, Callee::Query(site) if site.empty_plan.is_some()),
            )
            .unwrap();
        let Callee::Query(site) = image.sites[terminal].callee else {
            unreachable!("the selected call has a query terminal");
        };
        let plan = site.empty_plan.unwrap();
        let stage = image
            .empty_query_callback(plan.last_callback.expect("selected mapper"))
            .unwrap();
        assert_eq!(stage.depth, 3);
        assert_eq!(stage.previous, None);
        let ExprKind::Call(Target::Builtin(CoreOp::QuerySelect), args) =
            &ir.program().node(stage.origin).kind
        else {
            panic!("verified Select stage");
        };
        let ExprKind::Closure { body, .. } = ir.program().node(args[0]).kind else {
            panic!("authored mapper");
        };
        assert_eq!(stage.mapper, EmptyQueryMapper::User(body));
        for last_callback in [None, Some(plan.source)] {
            image.sites[terminal].callee = Callee::Query(QuerySite {
                empty_plan: Some(EmptyQueryPlan {
                    last_callback,
                    ..plan
                }),
                ..site
            });
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
        image.sites[terminal].callee = Callee::Query(site);
        for forged in [
            EmptyQueryCallbackStage { depth: 2, ..stage },
            EmptyQueryCallbackStage {
                mapper: EmptyQueryMapper::Projection(args[0]),
                ..stage
            },
        ] {
            image.empty_query_callbacks[0] = forged;
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
    }

    #[test]
    fn empty_query_profile_rechecks_distinct_links_and_limits_symbolic_record_uses() {
        let source = r#"<< df
<< query
empty(unit:()):#.{id:z,cell:~a} := #[]
!^ =>
    filtered := query.filter (\row -> = (.id row) 0z) (query.from (empty ()))
    chosen := query.select (\row -> .{key := .id row, cell := .cell row}) (query.limit 2n filtered)
    info := query.profile chosen
    alias := info
    ! print (.plan alias, .rows alias, .work alias, df.schema (.table alias))
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified empty profile");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let plan = image
            .sites
            .iter()
            .find_map(|call| match call.callee {
                Callee::Query(site) if site.operation == CoreOp::QueryProfile => site.empty_plan,
                _ => None,
            })
            .expect("exact Profile terminal");
        let last = image
            .empty_query_callback(plan.last_callback.unwrap())
            .unwrap();
        let first = image.empty_query_callback(last.previous.unwrap()).unwrap();
        assert_eq!((plan.depth, last.depth, first.depth), (4, 4, 2));
        assert_ne!(last.mapper, first.mapper);
        assert_eq!(first.previous, None);
        let last_slot = image
            .empty_query_callbacks
            .iter()
            .position(|stage| stage.origin == last.origin)
            .unwrap();
        for previous in [None, Some(last.origin), Some(plan.source)] {
            image.empty_query_callbacks[last_slot] = EmptyQueryCallbackStage { previous, ..last };
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
        for unsupported_use in ["alias", ".cell (.table alias)"] {
            let alternative = source.replace(
                "(.plan alias, .rows alias, .work alias, df.schema (.table alias))",
                &format!("({unsupported_use})"),
            );
            let syntax = crate::parser::parse(&alternative).unwrap();
            let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            assert!(
                ExecutableModule::admit_strict_actions(checked.execution_ir())
                    .unwrap()
                    .is_none()
            );
        }
    }
}
