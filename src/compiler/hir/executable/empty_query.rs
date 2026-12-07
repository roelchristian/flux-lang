//! Exact plans over certified symbolic tables and their closed compositions.
use super::*;
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroUsize,
};

mod absent_filter;
mod call_flow;
mod closed_suffix;
mod explain;
mod limit_extent;
mod re_source;
mod reshape;
mod retained_suffix;
mod signed_join;
mod staged_mapper;
mod tuple_limit;
pub(crate) use closed_suffix::checked_closed_query_suffix;
pub(crate) use retained_suffix::{bundle_instance, EmptyQuerySuffixApplication};
pub(crate) use signed_join::{
    EmptyQueryJoin, OrdinaryQueryCall, OrdinaryQueryLink, OrdinaryQueryPlan, QueryJoinInput,
    QueryJoinSite,
};
pub(crate) use staged_mapper::EmptyQueryMapperApplication;
pub(crate) use tuple_limit::EmptyQueryTupleLimit;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmptyQueryPlan {
    pub(crate) source: ExprId,
    pub(crate) anchor: QueryPlanAnchor,
    pub(crate) depth: usize,
    pub(crate) last_callback: Option<ExprId>,
    pub(crate) output_class: QueryTableClass,
    /// The first class-changing zero Limit after the last linked stage.
    pub(crate) zero_limit_depth: Option<NonZeroUsize>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueryPlanAnchor {
    Table(TableValueKind),
    MaterializedTable(TableValueKind),
    Join,
}

impl QueryPlanAnchor {
    pub(crate) fn table_kind(self) -> Option<TableValueKind> {
        match self {
            Self::Table(kind) | Self::MaterializedTable(kind) => Some(kind),
            Self::Join => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EmptyQueryReturn {
    Plan { body: ExprId, plan: EmptyQueryPlan },
    Table { body: ExprId, kind: TableValueKind },
}

impl EmptyQueryReturn {
    pub(crate) const fn body(self) -> ExprId {
        match self {
            Self::Plan { body, .. } | Self::Table { body, .. } => body,
        }
    }

    pub(crate) fn accepts_type(self, source: &HirProgram, ty: &Type) -> bool {
        let same_carrier = match self {
            Self::Plan { .. } => ty.query_row().is_some(),
            Self::Table { .. } => matches!(ty, Type::Table(_)),
        };
        same_carrier && signature_instance_in(Some(source), &source.node(self.body()).ty, ty)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmptyQueryCallbackStage {
    pub(crate) origin: ExprId,
    pub(crate) depth: usize,
    pub(crate) mapper: Option<EmptyQueryMapper>,
    pub(crate) source: EmptyQueryCallbackSource,
    pub(crate) previous: Option<ExprId>,
    pub(crate) input_class: QueryTableClass,
    pub(crate) output_class: QueryTableClass,
    pub(crate) zero_limit_depth: Option<NonZeroUsize>,
}

impl EmptyQueryCallbackStage {
    fn new(
        origin: ExprId,
        mapper: Option<EmptyQueryMapper>,
        source: EmptyQueryCallbackSource,
        input: EmptyQueryPlan,
        output: EmptyQueryPlan,
    ) -> Self {
        Self {
            origin,
            depth: output.depth,
            mapper,
            source,
            previous: input.last_callback,
            input_class: input.output_class,
            output_class: output.output_class,
            zero_limit_depth: input.zero_limit_depth,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EmptyQueryCallbackSource {
    Direct,
    Staged {
        prefix: ExprId,
        reference: ExprId,
    },
    Reshape {
        preserves_input: bool,
    },
    ClosedUnary {
        operation: CoreOp,
        summary: Option<EmptyQueryMapper>,
        summary_closure: Option<ExprId>,
    },
    RetainedUnary {
        reference: ExprId,
        input: ExprId,
        callback: Option<ExprId>,
        preserves_input: bool,
        summary: Option<(ExprId, EmptyQueryMapper)>,
        summary_closure: Option<ExprId>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueryTableClass {
    Empty,
    AbsentOptionals,
    Closed,
}

impl From<TableValueKind> for QueryTableClass {
    fn from(kind: TableValueKind) -> Self {
        match kind {
            TableValueKind::Empty => Self::Empty,
            TableValueKind::AbsentOptionals => Self::AbsentOptionals,
        }
    }
}

impl QueryTableClass {
    pub(crate) fn aggregate_output(self) -> Self {
        match self {
            Self::Empty => Self::Empty,
            Self::AbsentOptionals | Self::Closed => Self::Closed,
        }
    }

    pub(crate) fn table_kind(self) -> Option<TableValueKind> {
        match self {
            Self::Empty => Some(TableValueKind::Empty),
            Self::AbsentOptionals => Some(TableValueKind::AbsentOptionals),
            Self::Closed => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EmptyQueryMapper {
    User(ExprId),
    Projection(ExprId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EmptyQueryApplication {
    Source {
        reference: ExprId,
        anchor: QueryPlanAnchor,
    },
    Terminal {
        reference: ExprId,
        operation: CoreOp,
        plan: EmptyQueryPlan,
    },
    Explain {
        reference: ExprId,
    },
    Limit {
        reference: ExprId,
        prefix: ExprId,
    },
    TupleLimit(EmptyQueryTupleLimit),
    MapperPrefix(EmptyQueryMapperApplication),
    Mapper(EmptyQueryMapperApplication),
    Suffix(EmptyQuerySuffixApplication),
}

impl EmptyQueryApplication {
    pub(crate) fn reference(self) -> (ExprId, CoreOp) {
        match self {
            Self::Source { reference, .. } => (reference, CoreOp::QueryFrom),
            Self::Terminal {
                reference,
                operation,
                ..
            } => (reference, operation),
            Self::Explain { reference } => (reference, CoreOp::QueryExplain),
            Self::Limit { reference, .. } => (reference, CoreOp::QueryLimit),
            Self::TupleLimit(proof) => (proof.reference, CoreOp::QueryLimit),
            Self::MapperPrefix(proof) | Self::Mapper(proof) => (proof.reference, proof.operation),
            Self::Suffix(proof) => (proof.reference, proof.operation),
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
    Join(signed_join::JoinStage),
    Callback {
        operation: CoreOp,
        mapper: EmptyQueryMapper,
        reference: ExprId,
        application: Option<EmptyQueryMapperApplication>,
    },
    ClosedUnary {
        operation: CoreOp,
        mapper: Option<EmptyQueryMapper>,
        references: [Option<(ExprId, ExprId)>; 2],
        accepts_absent: bool,
        summary: Option<EmptyQueryMapper>,
        summary_closure: Option<ExprId>,
    },
    Reshape {
        body: ExprId,
        reference: ExprId,
        output: reshape::ReshapeResult,
    },
}

#[derive(Default)]
pub(super) struct EmptyQueries {
    constructors: HashMap<ExprId, CoreOp>,
    terminals: HashMap<ExprId, EmptyQueryPlan>,
    explanations: HashMap<ExprId, ExprId>,
    applications: HashMap<ExprId, EmptyQueryApplication>,
    references: HashMap<ExprId, CoreOp>,
    limit_references: HashSet<ExprId>,
    limit_prefixes: HashMap<ExprId, NativePrefixSite>,
    callback_references: HashSet<ExprId>,
    callback_uses: HashMap<(ExprId, ExprId), ExprId>,
    callback_links: Vec<EmptyQueryCallbackStage>,
    join_links: Vec<EmptyQueryJoin>,
    ordinary_query_links: Vec<OrdinaryQueryLink>,
    retained_suffix_references: HashSet<ExprId>,
    sort_factory_calls: HashMap<ExprId, ExprId>,
    sort_factories: HashSet<ExprId>,
    retained_suffix_bundles: HashSet<ExprId>,
    reference_values: HashSet<ExprId>,
    values: HashMap<ExprId, EmptyQueryPlan>,
    query_returns: HashMap<ExprId, EmptyQueryReturn>,
    plan_suppliers: HashSet<ExprId>,
    tables: HashMap<ExprId, TableValueKind>,
    profiles: HashMap<ExprId, TableValueKind>,
    rejected: HashSet<ExprId>,
    rejected_passive_uses: HashSet<ExprId>,
}

impl EmptyQueries {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&Definition],
        verified_table: impl Fn(ExprId) -> Option<TableValueKind>,
    ) -> Self {
        let ir = ExecutionIr::from_prepared(source);
        let mut result = Self::default();
        let mut possible_re_sources = Vec::new();
        for index in 0..source.arena.len() {
            let origin = ExprId(index);
            let Some(site) = re_source::SourceSite::at(ir, bindings, origin) else {
                continue;
            };
            if let Some(kind) = verified_table(site.operand) {
                let anchor = QueryPlanAnchor::Table(kind);
                let plan = re_source::table_plan(origin, anchor).expect("table source anchor");
                result.values.insert(origin, plan);
                result.record_source(origin, site, anchor);
            } else {
                possible_re_sources.push((origin, site));
            }
        }
        let retained_suffixes: HashMap<_, _> = source
            .arena
            .iter()
            .enumerate()
            .filter(|(_, node)| {
                matches!(
                    node.kind,
                    ExprKind::Call(Target::Builtin(CoreOp::Apply | CoreOp::ApplyTuple), _)
                )
            })
            .filter_map(|(index, _)| {
                let origin = ExprId(index);
                let suffix = retained_suffix::RetainedSuffix::admit(
                    source,
                    bindings,
                    &scopes.parents,
                    origin,
                )?;
                Some((origin, suffix))
            })
            .collect();
        if result.values.is_empty() && retained_suffixes.is_empty() {
            return result;
        }
        let mut stages = HashMap::new();
        let mut ordinary_queries = signed_join::OrdinaryQueries::default();
        let mut closed_table_bodies = None;
        for (index, node) in source.arena.iter().enumerate() {
            if !fixed_query_in(source, &node.ty) {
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
                .or_else(|| signed_join::stage(ir, bindings, origin, &mut ordinary_queries))
                .or_else(|| {
                    closed_suffix::stage(ir, bindings, scopes, origin, &mut closed_table_bodies)
                })
                .or_else(|| reshape::stage(ir, bindings, scopes, origin, &mut closed_table_bodies))
                .or_else(|| {
                    let candidate = staged_mapper::admit(ir, bindings, origin)?;
                    let proof = candidate.application;
                    if scopes.native_prefix_site(proof.prefix).is_some()
                        || scopes.native_template(proof.reference)
                            && proof.operation != CoreOp::QueryFilter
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
                })
                .or_else(|| {
                    let suffix = retained_suffixes.get(&origin)?;
                    match suffix.operation {
                        CoreOp::QuerySelect | CoreOp::QueryFilter => callback_stage_for_operands(
                            source,
                            bindings,
                            suffix.operation,
                            suffix.callback?,
                            suffix.input,
                        ),
                        CoreOp::QueryReshape => reshape::stage_for_operands(
                            ir,
                            bindings,
                            scopes,
                            &mut closed_table_bodies,
                            suffix.callback?,
                            suffix.input,
                        ),
                        _ => {
                            let site = closed_suffix::checked_operands(
                                source,
                                origin,
                                suffix.operation,
                                &suffix.operands,
                            )?;
                            closed_suffix::stage_for_site(
                                ir,
                                bindings,
                                scopes,
                                origin,
                                &mut closed_table_bodies,
                                site,
                            )
                        }
                    }
                });
            if let Some(stage) = stage {
                stages.insert(origin, stage);
            }
        }
        let mut calls = call_flow::PlanCalls::derive(source, bindings, scopes, definitions);
        let re_sources = possible_re_sources
            .into_iter()
            .filter_map(|(origin, site)| {
                Some((origin, (site, site.supplier(ir, bindings, &calls)?)))
            })
            .collect();
        let mut live_mappers = HashMap::new();
        let mut joins = HashMap::new();
        let formals = {
            let mut trace = PlanTrace {
                source,
                bindings,
                calls: &calls,
                values: &mut result.values,
                stages: &stages,
                re_sources: &re_sources,
                live_mappers: &mut live_mappers,
                joins: &mut joins,
                traced: HashSet::new(),
                traced_formals: HashSet::new(),
                formals: HashMap::new(),
            };
            for (index, node) in source.arena.iter().enumerate() {
                if fixed_query_in(source, &node.ty) {
                    trace.visit(ExprId(index));
                }
            }
            trace.formals
        };
        calls.record_formals(formals);
        for (&origin, &(site, _)) in &re_sources {
            if let Some(plan) = result.values.get(&origin) {
                result.record_source(origin, site, plan.anchor);
            }
        }
        let mut returned_values = HashSet::new();
        for (&origin, &plan) in &result.values {
            let Some(body) = calls.return_body(origin) else {
                continue;
            };
            result
                .query_returns
                .insert(origin, EmptyQueryReturn::Plan { body, plan });
            for value in std::iter::successors(Some(body), |&id| calls.tail_value(id)) {
                if !returned_values.insert(value) {
                    break;
                }
            }
        }

        // A factory with a certified query consumer changes the return guard
        // for all its calls. Find those owners before considering their closed
        // consumers, regardless of the authored order of the two calls.
        result.sort_factories = retained_suffixes
            .iter()
            .filter_map(|(origin, suffix)| {
                let factory = suffix.factory?;
                (stages.contains_key(origin) && result.values.contains_key(origin))
                    .then_some(factory.body)
            })
            .collect();

        let mut tuple_inputs = HashSet::new();
        let mut guarded_bundles = HashSet::new();
        let mut bundle_loads = HashSet::new();
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            if calls.supply(origin).is_some() {
                result.plan_suppliers.insert(origin);
            }
            if !fixed_query_in(source, &node.ty) {
                continue;
            }
            let retained = retained_suffixes.get(&origin).filter(|suffix| {
                stages.contains_key(&origin)
                    && (result.values.contains_key(&origin)
                        || !suffix.symbolic
                            && suffix.factory.is_none_or(|factory| {
                                result.sort_factories.contains(&factory.body)
                            }))
            });
            if let Some(suffix) = retained {
                result.retained_suffix_references.insert(suffix.reference);
                if let Some(factory) = suffix.factory {
                    result
                        .sort_factory_calls
                        .insert(factory.call, suffix.reference);
                }
                if suffix.operation != CoreOp::QueryFilter
                    || !scopes.native_template(suffix.reference)
                {
                    result.references.insert(suffix.reference, suffix.operation);
                }
                result
                    .reference_values
                    .extend(suffix.callees.iter().copied());
                let signed = result.values.contains_key(&origin);
                if let Some(bundle) = suffix.input_bundle.filter(|_| signed) {
                    tuple_inputs.insert((bundle, suffix.input));
                }
                for bundle in &suffix.bundles {
                    result.reference_values.insert(bundle.literal);
                    result.reference_values.extend(bundle.loads.iter().copied());
                    bundle_loads.extend(bundle.loads.iter().copied());
                    if !bundle.loads.is_empty()
                        && (!suffix.applications.is_empty()
                            || signed && suffix.input_bundle == Some(bundle.literal))
                    {
                        guarded_bundles.insert(bundle.literal);
                        result.retained_suffix_bundles.insert(bundle.literal);
                        result
                            .retained_suffix_bundles
                            .extend(bundle.loads.iter().copied());
                    }
                }
                for &(application, proof) in &suffix.applications {
                    result
                        .applications
                        .insert(application, EmptyQueryApplication::Suffix(proof));
                }
            }
            if let Some(plan) = result.values.get(&origin).copied() {
                if let Some(stage) = stages.get(&origin) {
                    match stage.kind {
                        QueryStageKind::Join(join) => {
                            let proof = joins[&origin];
                            result.constructors.insert(origin, proof.operation);
                            for (operand, reference) in join.references.into_iter().flatten() {
                                result.record_callback_use(
                                    source,
                                    origin,
                                    Some(operand),
                                    reference,
                                );
                            }
                            result.join_links.push(proof);
                        }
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
                        QueryStageKind::Reshape {
                            body,
                            reference,
                            output,
                        } => {
                            let preserves_input = matches!(output, reshape::ReshapeResult::Input);
                            let callback_source = if let Some(suffix) = retained {
                                if !suffix.applications.is_empty() {
                                    result.record_callback_use(
                                        source,
                                        suffix.callback_parent,
                                        suffix.callback,
                                        reference,
                                    );
                                }
                                EmptyQueryCallbackSource::RetainedUnary {
                                    reference: suffix.reference,
                                    input: suffix.input,
                                    callback: suffix.callback,
                                    preserves_input,
                                    summary: None,
                                    summary_closure: None,
                                }
                            } else {
                                result.constructors.insert(origin, CoreOp::QueryReshape);
                                result.record_callback_use(source, origin, None, reference);
                                EmptyQueryCallbackSource::Reshape { preserves_input }
                            };
                            result.callback_links.push(EmptyQueryCallbackStage::new(
                                origin,
                                Some(EmptyQueryMapper::User(body)),
                                callback_source,
                                result.values[&stage.input],
                                plan,
                            ));
                        }
                        QueryStageKind::Callback {
                            operation,
                            reference,
                            mapper,
                            application,
                        } => {
                            let (use_at, operand, callback_source) =
                                if let Some(proof) = application {
                                    // A generalized Filter may also supply the
                                    // ordinary retained-prefix path. Keep its
                                    // existing template identity across both uses.
                                    if !scopes.native_template(proof.reference) {
                                        result.references.insert(proof.reference, proof.operation);
                                    }
                                    result.applications.insert(
                                        proof.prefix,
                                        EmptyQueryApplication::MapperPrefix(proof),
                                    );
                                    result
                                        .applications
                                        .insert(origin, EmptyQueryApplication::Mapper(proof));
                                    (
                                        proof.prefix,
                                        Some(proof.mapper_operand),
                                        EmptyQueryCallbackSource::Staged {
                                            prefix: proof.prefix,
                                            reference: proof.reference,
                                        },
                                    )
                                } else if let Some(suffix) = retained {
                                    (
                                        suffix.callback_parent,
                                        suffix.callback,
                                        EmptyQueryCallbackSource::RetainedUnary {
                                            reference: suffix.reference,
                                            input: suffix.input,
                                            callback: suffix.callback,
                                            preserves_input: false,
                                            summary: None,
                                            summary_closure: None,
                                        },
                                    )
                                } else {
                                    result.constructors.insert(origin, operation);
                                    (origin, None, EmptyQueryCallbackSource::Direct)
                                };
                            result.record_callback_use(source, use_at, operand, reference);
                            result.callback_links.push(EmptyQueryCallbackStage::new(
                                origin,
                                Some(mapper),
                                callback_source,
                                result.values[&stage.input],
                                plan,
                            ));
                        }
                        QueryStageKind::ClosedUnary {
                            operation,
                            mapper,
                            references,
                            summary,
                            summary_closure,
                            ..
                        } => {
                            let callback_source = if let Some(suffix) = retained {
                                for (operand, reference) in references.into_iter().flatten() {
                                    let parent = suffix
                                        .summary
                                        .filter(|(summary, _)| *summary == operand)
                                        .map_or(suffix.callback_parent, |(_, parent)| parent);
                                    result.record_callback_use(
                                        source,
                                        parent,
                                        Some(operand),
                                        reference,
                                    );
                                }
                                EmptyQueryCallbackSource::RetainedUnary {
                                    reference: suffix.reference,
                                    input: suffix.input,
                                    callback: suffix.callback,
                                    preserves_input: false,
                                    summary: suffix
                                        .summary
                                        .zip(summary)
                                        .map(|((operand, _), mapper)| (operand, mapper)),
                                    summary_closure,
                                }
                            } else {
                                result.constructors.insert(origin, operation);
                                for (operand, reference) in references.into_iter().flatten() {
                                    result.record_callback_use(
                                        source,
                                        origin,
                                        Some(operand),
                                        reference,
                                    );
                                }
                                EmptyQueryCallbackSource::ClosedUnary {
                                    operation,
                                    summary,
                                    summary_closure,
                                }
                            };
                            result.callback_links.push(EmptyQueryCallbackStage::new(
                                origin,
                                mapper,
                                callback_source,
                                result.values[&stage.input],
                                plan,
                            ));
                        }
                    }
                }
            }
        }
        result.ordinary_query_links = ordinary_queries.used_links(&result.join_links);
        result.references.extend(
            calls
                .run_references()
                .map(|reference| (reference, CoreOp::QueryMaterialize)),
        );
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            result.record_explanation(ir, bindings, origin);
            let Some(site) = re_source::TerminalSite::at(ir, bindings, origin)
                .or_else(|| calls.run_site(origin))
            else {
                continue;
            };
            let Some(query) = result.values.get(&site.operand).copied() else {
                continue;
            };
            if let Some(reference) = site.reference {
                result.references.insert(reference, site.operation);
                result.applications.insert(
                    origin,
                    EmptyQueryApplication::Terminal {
                        reference,
                        operation: site.operation,
                        plan: query,
                    },
                );
            } else {
                result.terminals.insert(origin, query);
            }
            if node.ty.find_map(Type::variable_id).is_some() {
                if let Some(kind) = query.output_class.table_kind() {
                    if site.operation == CoreOp::QueryProfile {
                        result.profiles.insert(origin, kind);
                    } else {
                        result.tables.insert(origin, kind);
                    }
                }
            }
        }
        for (origin, terminal, kind) in calls.table_paths() {
            if result.tables.get(&terminal) == Some(&kind) {
                result.tables.insert(origin, kind);
            }
        }
        for (call, body) in calls.table_returns() {
            if let Some(&kind) = result.tables.get(&body) {
                result
                    .query_returns
                    .insert(call, EmptyQueryReturn::Table { body, kind });
                result.tables.insert(call, kind);
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            if matches!(node.ty, Type::Record(_)) {
                if let Some(kind) = reaches(source, bindings, ExprId(index), |id| {
                    result.profiles.get(&id).copied()
                }) {
                    result.profiles.insert(ExprId(index), kind);
                }
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            if let ExprKind::Call(Target::Projection(label), args) = &node.kind {
                if let [profile] = args.as_slice() {
                    let origin = ExprId(index);
                    if label.as_ref() == "table" {
                        if let Some(kind) = result.profiles.get(profile).copied() {
                            if checked_profile_projection(source, origin, *profile) {
                                result.tables.insert(origin, kind);
                            }
                        }
                    }
                }
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            if matches!(node.ty, Type::Table(_)) {
                if let Some(kind) = reaches(source, bindings, ExprId(index), |id| {
                    result.tables.get(&id).copied()
                }) {
                    result.tables.insert(ExprId(index), kind);
                }
            }
        }
        if !guarded_bundles.is_empty() {
            for (index, node) in source.arena.iter().enumerate() {
                let origin = ExprId(index);
                if matches!(node.kind, ExprKind::Load(_))
                    && matches!(node.ty, Type::Tuple(_))
                    && !bundle_loads.contains(&origin)
                    && retained_suffix::argument_bundle(source, bindings, origin)
                        .is_some_and(|bundle| guarded_bundles.contains(&bundle.literal))
                {
                    result.rejected.insert(origin);
                }
            }
        }
        if !result.sort_factories.is_empty() {
            for (index, node) in source.arena.iter().enumerate() {
                let symbol = match node.kind {
                    ExprKind::Call(Target::Symbol(symbol), _)
                    | ExprKind::Reference(Target::Symbol(symbol)) => symbol,
                    _ => continue,
                };
                let origin = ExprId(index);
                if bindings
                    .callable_body(symbol)
                    .is_some_and(|body| result.sort_factories.contains(&body))
                    && !result.sort_factory_calls.contains_key(&origin)
                {
                    result.rejected.insert(origin);
                }
            }
        }
        let stored = table_layouts::monomorphic_bindings(source, definitions);
        for &origin in result.values.keys() {
            let exact_terminal = scopes.parents[origin.0].is_some_and(|parent| {
                if result.explanations.get(&ExprId(parent)) == Some(&origin) {
                    return true;
                }
                let direct = result.terminals.contains_key(&ExprId(parent));
                let reference = matches!(result.applications.get(&ExprId(parent)), Some(EmptyQueryApplication::Terminal { .. }));
                (direct || reference)
                    && matches!(&source.arena[parent].kind, ExprKind::Call(_, args) if args.last() == Some(&origin))
            });
            let exact_stage = scopes.parents[origin.0].is_some_and(|parent| {
                let parent = ExprId(parent);
                result.values.contains_key(&parent) && stages.get(&parent).is_some_and(|stage| {
                    stage.input == origin
                        || matches!(stage.kind, QueryStageKind::Join(join) if join.right == origin)
                })
            });
            let exact_tuple = scopes.parents[origin.0].is_some_and(|bundle| {
                tuple_inputs.contains(&(ExprId(bundle), origin))
                    || scopes.parents[bundle].is_some_and(|parent| {
                        matches!(result.applications.get(&ExprId(parent)),
                        Some(EmptyQueryApplication::TupleLimit(proof))
                            if proof.bundle == ExprId(bundle) && proof.input == origin)
                    })
            });
            let exact_supply = scopes.parents[origin.0]
                .is_some_and(|parent| calls.supply(ExprId(parent)) == Some(origin));
            if !stored.contains(&origin)
                && !returned_values.contains(&origin)
                && !exact_terminal
                && !exact_stage
                && !exact_tuple
                && !exact_supply
            {
                result.rejected.insert(origin);
            }
        }
        for &origin in result.profiles.keys() {
            let projected = scopes.parents[origin.0]
                .is_some_and(|parent| checked_profile_projection(source, ExprId(parent), origin));
            if !stored.contains(&origin) && !projected {
                if scopes.parents[origin.0].is_some() {
                    result.rejected_passive_uses.insert(origin);
                } else {
                    result.rejected.insert(origin);
                }
            }
        }
        for (&origin, &kind) in &result.tables {
            if !stored.contains(&origin)
                && !calls.owns_table_path(origin, &result.tables)
                && scopes.parents[origin.0].is_some_and(|parent| {
                    let parent = ExprId(parent);
                    let re_sourced = re_sources.get(&parent).is_some_and(|(site, _)| {
                        site.operand == origin && result.values.contains_key(&parent)
                    });
                    !re_sourced
                        && !table_layouts::passive_observation(
                            source, bindings, parent, origin, kind,
                        )
                })
            {
                result.rejected_passive_uses.insert(origin);
            }
        }
        result.check_reference_uses(source, bindings, scopes, definitions, &stored, &calls);
        result
    }

    fn record_source(
        &mut self,
        origin: ExprId,
        site: re_source::SourceSite,
        anchor: QueryPlanAnchor,
    ) {
        if let Some(reference) = site.reference {
            self.references.insert(reference, CoreOp::QueryFrom);
            self.applications
                .insert(origin, EmptyQueryApplication::Source { reference, anchor });
        } else {
            self.constructors.insert(origin, CoreOp::QueryFrom);
        }
    }

    fn record_callback_use(
        &mut self,
        source: &HirProgram,
        call: ExprId,
        operand: Option<ExprId>,
        reference: ExprId,
    ) {
        let operand = operand.or_else(|| match &source.node(call).kind {
            ExprKind::Call(_, args) => args.first().copied(),
            _ => None,
        });
        if let Some(operand) = operand {
            self.callback_references.insert(reference);
            self.callback_uses.insert((call, operand), reference);
        }
    }

    fn check_reference_uses(
        &mut self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&Definition],
        monomorphic: &HashSet<ExprId>,
        calls: &call_flow::PlanCalls<'_>,
    ) {
        if self.references.is_empty()
            && self.limit_references.is_empty()
            && self.callback_references.is_empty()
            && self.retained_suffix_references.is_empty()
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
                let suffix_reference = self.retained_suffix_references.contains(&reference);
                let suffix = suffix_reference
                    || self.sort_factory_calls.contains_key(&reference)
                    || matches!(self.applications.get(&reference), Some(EmptyQueryApplication::Suffix(proof)) if !proof.saturated());
                let shared_operation = match (suffix_reference, &source.node(reference).kind) {
                    (
                        true,
                        ExprKind::Reference(Target::Builtin(
                            operation @ (CoreOp::QuerySelect
                            | CoreOp::QueryFilter
                            | CoreOp::QueryAggregate),
                        )),
                    ) => Some(*operation),
                    _ => None,
                };
                if suffix {
                    if self.reference_values.contains(&origin) {
                        break;
                    }
                    if shared_operation.is_none() {
                        self.rejected.insert(origin);
                        break;
                    }
                }
                let unary_reference = self
                    .references
                    .get(&reference)
                    .copied()
                    .or(shared_operation);
                let limit_reference = self.limit_references.contains(&reference);
                let limit_prefix = self.limit_prefixes.contains_key(&reference);
                let callback_reference = self.callback_references.contains(&reference);
                let mapper_prefix = matches!(
                    self.applications.get(&reference),
                    Some(EmptyQueryApplication::MapperPrefix(_))
                );
                if unary_reference.is_some()
                    || limit_reference
                    || limit_prefix
                    || callback_reference
                    || mapper_prefix
                {
                    self.reference_values.insert(origin);
                    let applied = scopes.parents[index].is_some_and(|parent| {
                        let parent = ExprId(parent);
                        if calls.exact_run_use(parent, origin, reference) {
                            return true;
                        }
                        if callback_reference {
                            return self.callback_uses.get(&(parent, origin)) == Some(&reference);
                        }
                        let ExprKind::Call(_, args) = &source.node(parent).kind else {
                            return false;
                        };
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
                        if shared_operation == Some(CoreOp::QueryFilter)
                            && scopes.native_prefix_site(parent).is_some_and(|site| {
                                site.operation == CoreOp::QueryFilter && site.template == reference
                            })
                        {
                            return true;
                        }
                        let Some(application) = self.applications.get(&parent) else {
                            return false;
                        };
                        match application {
                            EmptyQueryApplication::Limit { prefix, .. } => {
                                limit_prefix && *prefix == reference
                            }
                            _ => {
                                unary_reference.is_some() && application.reference().0 == reference
                            }
                        }
                    });
                    let stored = if limit_prefix || mapper_prefix {
                        monomorphic
                    } else {
                        &stored
                    };
                    // A bare operator may also serve an independently
                    // witnessed use of its generic signature.
                    let witnessed_reference = callback_reference
                        || shared_operation.is_some()
                        || unary_reference.is_some_and(|operation| {
                            matches!(
                                operation,
                                CoreOp::QueryFrom
                                    | CoreOp::QueryMaterialize
                                    | CoreOp::QueryProfile
                                    | CoreOp::QueryExplain
                                    | CoreOp::QuerySelect
                                    | CoreOp::QueryFilter
                            )
                        });
                    let legacy = limit_reference && scopes.native_template(reference)
                        || limit_prefix && scopes.native_prefix_site(reference).is_some()
                        || witnessed_reference && scopes.witnessed_native_operand(origin, &node.ty);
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
        self.references.contains_key(&origin)
    }

    pub(super) fn retains_bundle(&self, origin: ExprId) -> bool {
        self.retained_suffix_bundles.contains(&origin)
    }

    pub(super) fn sort_factory_call(&self, origin: ExprId) -> Option<ExprId> {
        self.sort_factory_calls.get(&origin).copied()
    }

    pub(super) fn sort_factory(&self, body: ExprId) -> bool {
        self.sort_factories.contains(&body)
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

    pub(super) fn join_links(&self) -> &[EmptyQueryJoin] {
        &self.join_links
    }

    pub(super) fn ordinary_query_links(&self) -> &[OrdinaryQueryLink] {
        &self.ordinary_query_links
    }

    pub(super) fn retains_query(&self, origin: ExprId) -> bool {
        self.values.contains_key(&origin)
    }

    pub(super) fn query_return(&self, origin: ExprId) -> Option<EmptyQueryReturn> {
        self.query_returns.get(&origin).copied()
    }

    pub(super) fn plan_supplier(&self, origin: ExprId) -> bool {
        self.plan_suppliers.contains(&origin)
    }

    pub(super) fn table_kind(&self, origin: ExprId) -> Option<TableValueKind> {
        self.tables.get(&origin).copied()
    }

    pub(super) fn retains_profile(&self, origin: ExprId) -> bool {
        self.profiles.contains_key(&origin)
    }

    pub(super) fn rejects(&self, origin: ExprId) -> bool {
        self.rejected.contains(&origin)
    }

    pub(super) fn rejects_passive_use(&self, origin: ExprId) -> bool {
        self.rejected_passive_uses.contains(&origin)
    }
}

fn symbolic_query(ty: &Type) -> bool {
    ty.query_row().is_some() && ty.find_map(Type::variable_id).is_some() && !has_residual_row(ty)
}

fn fixed_query_in(source: &HirProgram, ty: &Type) -> bool {
    fixed_query(ty) || signed_join::closed_query_row(source, ty).is_some()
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

struct PlanTrace<'a, 'program> {
    source: &'program HirProgram,
    bindings: &'a captura::CapturaBindings,
    calls: &'a call_flow::PlanCalls<'program>,
    values: &'a mut HashMap<ExprId, EmptyQueryPlan>,
    stages: &'a HashMap<ExprId, QueryStage>,
    re_sources: &'a HashMap<ExprId, (re_source::SourceSite, re_source::SourceSupplier)>,
    live_mappers: &'a mut HashMap<(CoreOp, ExprId), bool>,
    joins: &'a mut HashMap<ExprId, EmptyQueryJoin>,
    traced: HashSet<ExprId>,
    traced_formals: HashSet<SymbolId>,
    formals: HashMap<SymbolId, call_flow::FormalProof>,
}

impl PlanTrace<'_, '_> {
    fn visit(&mut self, origin: ExprId) {
        enum Visit {
            Inspect(ExprId),
            InspectFormal(SymbolId),
            ComposeFormal(SymbolId),
            FormalLoad(ExprId, SymbolId),
            NamedRunSource(ExprId, SymbolId),
            Compose { origin: ExprId, input: ExprId },
        }

        let mut path = vec![Visit::Inspect(origin)];
        while let Some(next) = path.pop() {
            match next {
                Visit::Inspect(origin) => {
                    if self.values.contains_key(&origin) || !self.traced.insert(origin) {
                        continue;
                    }
                    if let Some(owner) = self.calls.formal_load(self.source, origin) {
                        path.extend([
                            Visit::FormalLoad(origin, owner),
                            Visit::InspectFormal(owner),
                        ]);
                        continue;
                    }
                    let supplier = self.re_sources.get(&origin).map(|&(_, supplier)| supplier);
                    if let Some(re_source::SourceSupplier::NamedRun(owner)) = supplier {
                        path.extend([
                            Visit::NamedRunSource(origin, owner),
                            Visit::InspectFormal(owner),
                        ]);
                        continue;
                    }
                    let stage = self.stages.get(&origin);
                    let Some(input) = stage
                        .map(|stage| stage.input)
                        .or(match supplier {
                            Some(re_source::SourceSupplier::Terminal(terminal)) => Some(terminal),
                            _ => None,
                        })
                        .or_else(|| self.calls.value_edge(origin))
                        .or_else(|| alias_input(self.source, self.bindings, origin))
                    else {
                        continue;
                    };
                    path.push(Visit::Compose { origin, input });
                    if let Some(QueryStageKind::Join(join)) = stage.map(|stage| stage.kind) {
                        path.push(Visit::Inspect(join.right));
                    }
                    path.push(Visit::Inspect(input));
                    if let Some(owner) = self.calls.call_owner(origin) {
                        path.push(Visit::InspectFormal(owner));
                    }
                }
                Visit::InspectFormal(owner) => {
                    if self.traced_formals.insert(owner) {
                        // A formal is a conjunctive dependency on every direct caller.
                        // A cycle cannot create a Plan fact at either side of the edge.
                        path.push(Visit::ComposeFormal(owner));
                        path.extend(
                            self.calls
                                .formal_arguments(owner)
                                .iter()
                                .copied()
                                .map(Visit::Inspect),
                        );
                    }
                }
                Visit::ComposeFormal(owner) => {
                    if let Some(proof) =
                        self.calls
                            .prove_formal(self.source, self.bindings, owner, self.values)
                    {
                        self.formals.insert(owner, proof);
                    }
                }
                Visit::FormalLoad(origin, owner) => {
                    if let Some(proof) = self.formals.get(&owner) {
                        self.values.insert(origin, proof.plan);
                    }
                }
                Visit::NamedRunSource(origin, owner) => {
                    if let Some(plan) = self
                        .formals
                        .get(&owner)
                        .and_then(call_flow::FormalProof::materialized_kind)
                        .and_then(|kind| {
                            re_source::table_plan(origin, QueryPlanAnchor::MaterializedTable(kind))
                        })
                    {
                        self.values.insert(origin, plan);
                    }
                }
                Visit::Compose { origin, input } => {
                    if self
                        .calls
                        .call_owner(origin)
                        .is_some_and(|owner| !self.formals.contains_key(&owner))
                    {
                        continue;
                    }
                    let plan = if self.re_sources.contains_key(&origin) {
                        self.values
                            .get(&input)
                            .and_then(|upstream| upstream.output_class.table_kind())
                            .and_then(|kind| {
                                re_source::table_plan(
                                    origin,
                                    QueryPlanAnchor::MaterializedTable(kind),
                                )
                            })
                    } else {
                        self.compose(origin, input)
                    };
                    if let Some(plan) = plan {
                        self.values.insert(origin, plan);
                    }
                }
            }
        }
    }

    fn compose(&mut self, origin: ExprId, input: ExprId) -> Option<EmptyQueryPlan> {
        let stage = self.stages.get(&origin);
        if let Some(QueryStageKind::Join(join)) = stage.map(|stage| stage.kind) {
            let proof = join.prove(origin, input, self.values)?;
            self.joins.insert(origin, proof);
            return Some(EmptyQueryPlan {
                source: origin,
                anchor: QueryPlanAnchor::Join,
                depth: proof.depth,
                last_callback: None,
                output_class: proof.output_class,
                zero_limit_depth: None,
            });
        }
        let mut plan = *self.values.get(&input)?;
        let Some(stage) = stage else {
            return Some(plan);
        };
        plan.depth = plan.depth.checked_add(1)?;
        match stage.kind {
            QueryStageKind::Callback { .. } => {
                plan.output_class = callback_output(
                    self.source,
                    origin,
                    stage,
                    plan.output_class,
                    self.live_mappers,
                )?;
            }
            QueryStageKind::Reshape { output, .. } => {
                plan.output_class = output.output(plan.output_class);
            }
            QueryStageKind::ClosedUnary {
                operation,
                accepts_absent,
                ..
            } => {
                if plan.output_class == QueryTableClass::AbsentOptionals && !accepts_absent {
                    return None;
                }
                if operation == CoreOp::QueryAggregate {
                    plan.output_class = plan.output_class.aggregate_output();
                }
            }
            QueryStageKind::Limit
            | QueryStageKind::StagedLimit(_)
            | QueryStageKind::TupleLimit(_) => {
                if plan.output_class != QueryTableClass::Empty
                    && limit_extent::is_authored_zero(self.source, origin, stage.kind)
                {
                    plan.output_class = QueryTableClass::Empty;
                    plan.zero_limit_depth = NonZeroUsize::new(plan.depth);
                }
                return Some(plan);
            }
            QueryStageKind::Join(_) => unreachable!("binary plan already checked"),
        }
        plan.last_callback = Some(origin);
        plan.zero_limit_depth = None;
        Some(plan)
    }
}

fn callback_output(
    source: &HirProgram,
    origin: ExprId,
    stage: &QueryStage,
    input: QueryTableClass,
    live_mappers: &mut HashMap<(CoreOp, ExprId), bool>,
) -> Option<QueryTableClass> {
    let QueryStageKind::Callback {
        operation, mapper, ..
    } = stage.kind
    else {
        return None;
    };
    let closed = |id| {
        let ty = &source.node(id).ty;
        ty.find_map(Type::variable_id).is_none()
            && ty.find_map(Type::constructor_variable_id).is_none()
    };
    match input {
        QueryTableClass::Empty => return Some(QueryTableClass::Empty),
        QueryTableClass::AbsentOptionals => {
            let owner = match mapper {
                EmptyQueryMapper::User(body) => body,
                EmptyQueryMapper::Projection(reference) => reference,
            };
            if !*live_mappers
                .entry((operation, owner))
                .or_insert_with(|| absent_filter::checked_live_mapper(source, operation, mapper))
            {
                return None;
            }
        }
        QueryTableClass::Closed if !closed(stage.input) || !closed(origin) => return None,
        QueryTableClass::Closed => {}
    }
    match operation {
        CoreOp::QueryFilter => Some(input),
        CoreOp::QuerySelect if closed(origin) => Some(QueryTableClass::Closed),
        _ => None,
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

fn reaches<T>(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
    proved: impl Fn(ExprId) -> Option<T>,
) -> Option<T> {
    for _ in 0..32 {
        if let Some(proof) = proved(origin) {
            return Some(proof);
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

fn terminal_reference<'a>(
    source: &'a HirProgram,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<native_callable::UnaryCoreReference<'a>> {
    let checked = native_callable::checked_unary_core_reference(source, bindings, origin)?;
    (fixed_query_in(source, checked.input)
        && QuerySite::terminal_signature(checked.operation, checked.input, checked.output))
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
        && fixed_query_in(source, &node.ty)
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
    if !fixed_query_in(source, input)
        || !fixed_query_in(source, &node.ty)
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
    callback_stage_for_operands(ir.program(), bindings, operation, operand, input)
}

fn callback_stage_for_operands(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    operation: CoreOp,
    operand: ExprId,
    input: ExprId,
) -> Option<QueryStage> {
    let (reference, mapper) = checked_mapper(source, bindings, operand)?;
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
    origin: ExprId,
) -> Option<(ExprId, EmptyQueryMapper)> {
    checked_mapper_arity(source, bindings, origin, 1)
}

fn checked_mapper_arity(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
    maximum_arity: u16,
) -> Option<(ExprId, EmptyQueryMapper)> {
    let actual = &source.node(origin).ty;
    for _ in 0..32 {
        let node = source.node(origin);
        if node.lift_mode.is_some()
            || node.callee_type.is_some()
            || node.table_schema != source.instance_schema(&node.ty)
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
                return (flow.arity > 0
                    && flow.arity <= maximum_arity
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
        CoreOp::QueryReshape => reshape::signature(ir, origin).is_some(),
        CoreOp::QueryJoin | CoreOp::QueryLeft | CoreOp::QuerySemi | CoreOp::QueryAnti => {
            QueryJoinSite::check(ir, origin).is_some_and(|site| site.operation == operation)
        }
        CoreOp::QueryDistinct
        | CoreOp::QuerySort
        | CoreOp::QuerySortAsc
        | CoreOp::QuerySortDesc
        | CoreOp::QueryAggregate
        | CoreOp::QueryWindow => {
            checked_closed_query_suffix(ir, origin).is_some_and(|site| site.operation == operation)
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
report := &query.profile
alias := report
plan := @ from (empty ())
resolved := @ run (query.limit 2n plan)
info := @ alias (query.limit 3n plan)
!^ =>
    ! print (df.schema resolved, .work info, df.schema (.table info))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .expect("verified first-class query applications");
        verify::module(ir, &image).unwrap();
        let terminals: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, call)| match call.empty_query_application? {
                EmptyQueryApplication::Terminal {
                    reference,
                    operation,
                    plan,
                } => Some((index, reference, operation, plan)),
                _ => None,
            })
            .collect();
        let &[(.., first, _), (.., second, _)] = terminals.as_slice() else {
            panic!("expected two certified terminal applications");
        };
        assert_ne!(first, second);
        for (call, reference, operation, plan) in terminals {
            let original = image.sites[call].empty_query_application;
            assert_eq!(plan.depth, 2);
            let other_operation = if operation == first { second } else { first };
            for (reference, operation, plan) in [
                (plan.source, operation, plan),
                (reference, other_operation, plan),
                (
                    reference,
                    operation,
                    EmptyQueryPlan {
                        source: reference,
                        ..plan
                    },
                ),
                (
                    reference,
                    operation,
                    EmptyQueryPlan {
                        anchor: QueryPlanAnchor::Table(TableValueKind::AbsentOptionals),
                        ..plan
                    },
                ),
            ] {
                image.sites[call].empty_query_application = Some(EmptyQueryApplication::Terminal {
                    reference,
                    operation,
                    plan,
                });
                assert!(verify::module(ir, &image).is_err());
            }
            image.sites[call].empty_query_application = original;
        }
    }

    #[test]
    fn indirect_terminals_keep_the_exact_live_or_whole_table_callback() {
        let source = r#"<< df
<< query
make(unit:()):#.{id:z,value:?~t} := #[.{id := 1z,value := ?0} .{id := 3z,value := ?0}]
keep(row:.{id:z,value:?~t}):b := > (.id row) 1z
empty(unit:()):#.{tag:s,value:~t} := #[]
same(rows:#.{tag:s,value:~t}):#.{tag:s,value:~t} := rows
!^ =>
    active := query.filter &keep (query.from (make ()))
    barrier := query.reshape &same (query.from (empty ()))
    rows := @ &query.run barrier
    summary := @ &query.profile active
    ! print (df.schema rows, .work summary, df.schema (.table summary))
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified query terminals");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let terminals: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, call)| match call.empty_query_application? {
                EmptyQueryApplication::Terminal {
                    reference,
                    operation,
                    plan,
                } => Some((index, reference, operation, plan)),
                _ => None,
            })
            .collect();
        let &[(_, _, CoreOp::QueryMaterialize, reshape), (profile, reference, CoreOp::QueryProfile, live)] =
            terminals.as_slice()
        else {
            panic!("expected independently verified Run and Profile");
        };
        assert_eq!(
            reshape.anchor,
            QueryPlanAnchor::Table(TableValueKind::Empty)
        );
        assert_eq!(
            live.anchor,
            QueryPlanAnchor::Table(TableValueKind::AbsentOptionals)
        );
        assert_ne!(live.last_callback, reshape.last_callback);
        image.sites[profile].empty_query_application = Some(EmptyQueryApplication::Terminal {
            reference,
            operation: CoreOp::QueryProfile,
            plan: EmptyQueryPlan {
                last_callback: reshape.last_callback,
                ..live
            },
        });
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());

        let projected = source.replace("df.schema (.table summary)", ".value (.table summary)");
        let syntax = crate::parser::parse(&projected).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        assert!(
            ExecutableModule::admit_strict_actions(checked.execution_ir())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn stage_graph_checks_the_exact_source_classes_and_zero_limit_link() {
        let source = r#"<< df
<< query
make(unit:()):#.{id:z,value:?~t} := #[.{id := 1z,value := ?0} .{id := 3z,value := ?0}]
keep(row:.{id:z,value:?~t}):b := > (.id row) 1z
pick(row:.{id:z,value:?~t}):.{id:z} := .{id := .id row}
same(rows:#.{id:z}):#.{id:z} := rows
!^ =>
    from := &query.from
    initial := @ from (make ())
    active := query.filter &keep initial
    projected := query.select &pick active
    zeroed := query.limit 0n projected
    barrier := query.reshape &same zeroed
    info := @ &query.profile barrier
    ! print (.work info, .rows info, .id (.table info))
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified query stage graph");
        verify::module_with_seeded_choices(ir, &image).unwrap();

        let (source_slot, reference) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, site)| match site.empty_query_application {
                Some(EmptyQueryApplication::Source {
                    reference,
                    anchor: QueryPlanAnchor::Table(TableValueKind::AbsentOptionals),
                }) => Some((index, reference)),
                _ => None,
            })
            .expect("verified first-class absent source");
        let plan = image
            .sites
            .iter()
            .find_map(|site| match site.empty_query_application {
                Some(EmptyQueryApplication::Terminal { plan, .. }) => Some(plan),
                _ => None,
            })
            .expect("verified Profile terminal");
        let reshape = image
            .empty_query_callback(plan.last_callback.unwrap())
            .unwrap();
        let select = image
            .empty_query_callback(reshape.previous.unwrap())
            .unwrap();
        let filter = image
            .empty_query_callback(select.previous.unwrap())
            .unwrap();
        assert_eq!(plan.output_class, QueryTableClass::Empty);
        assert_eq!(plan.zero_limit_depth, None);
        assert_eq!(filter.input_class, QueryTableClass::AbsentOptionals);
        assert_eq!(filter.output_class, QueryTableClass::AbsentOptionals);
        assert_eq!(select.input_class, QueryTableClass::AbsentOptionals);
        assert_eq!(select.output_class, QueryTableClass::Closed);
        assert_eq!(reshape.input_class, QueryTableClass::Empty);
        assert_eq!(reshape.output_class, QueryTableClass::Empty);
        assert_eq!(reshape.zero_limit_depth, NonZeroUsize::new(4));

        let original = image.sites[source_slot].empty_query_application;
        for anchor in [
            QueryPlanAnchor::Table(TableValueKind::Empty),
            QueryPlanAnchor::MaterializedTable(TableValueKind::AbsentOptionals),
        ] {
            image.sites[source_slot].empty_query_application =
                Some(EmptyQueryApplication::Source { reference, anchor });
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
        image.sites[source_slot].empty_query_application = original;
        let index = image
            .empty_query_callbacks
            .iter()
            .position(|stage| stage.origin == reshape.origin)
            .unwrap();
        for forged in [
            EmptyQueryCallbackStage {
                input_class: QueryTableClass::Closed,
                ..reshape
            },
            EmptyQueryCallbackStage {
                output_class: QueryTableClass::Closed,
                ..reshape
            },
            EmptyQueryCallbackStage {
                zero_limit_depth: NonZeroUsize::new(3),
                ..reshape
            },
        ] {
            image.empty_query_callbacks[index] = forged;
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }

        let computed = source.replace("query.limit 0n", "query.limit (// 0n 1n)");
        let syntax = crate::parser::parse(&computed).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let image = lower::actions_with_seeded_choices(ir).expect("verified closed Reshape input");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let plan = image
            .sites
            .iter()
            .find_map(|site| match site.empty_query_application {
                Some(EmptyQueryApplication::Terminal { plan, .. }) => Some(plan),
                _ => None,
            })
            .expect("verified closed Profile terminal");
        let reshape = image
            .empty_query_callback(plan.last_callback.unwrap())
            .unwrap();
        assert_eq!(plan.output_class, QueryTableClass::Closed);
        assert_eq!(reshape.input_class, QueryTableClass::Closed);
        assert_eq!(reshape.output_class, QueryTableClass::Closed);
        assert_eq!(reshape.zero_limit_depth, None);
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
        assert_eq!(stage.mapper, Some(EmptyQueryMapper::User(body)));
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
                mapper: Some(EmptyQueryMapper::Projection(args[0])),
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
        let printed = "(.plan alias, .rows alias, .work alias, df.schema (.table alias))";
        let direct = source.replace(printed, "alias");
        let syntax = crate::parser::parse(&direct).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        assert!(
            ExecutableModule::admit_strict_actions(checked.execution_ir())
                .unwrap()
                .is_some()
        );
        let opaque = source.replace(printed, "(.cell (.table alias))");
        let syntax = crate::parser::parse(&opaque).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        assert!(
            ExecutableModule::admit_strict_actions(checked.execution_ir())
                .unwrap()
                .is_none()
        );
    }
}
