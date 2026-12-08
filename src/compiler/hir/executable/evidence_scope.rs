//! Lexical authority for ordinary type and residual row evidence, reconstructed
//! from the checked source tree. A body's own signature remains separate
//! from the evidence retained by its actual enclosing callable activations.
use super::*;
use crate::types::{Class, Scheme};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

mod read_only_table;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum TypeEvidenceKind {
    Type,
    Row,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TypeEvidenceCapture {
    pub(crate) owner: ExprId,
    pub(crate) variable: u32,
    pub(crate) kind: TypeEvidenceKind,
}

struct Scope {
    owner: ExprId,
    variables: Vec<u32>,
    scalar_classes: Vec<(u32, Class)>,
    formal_types: BTreeSet<u32>,
    rows: BTreeMap<u32, RowEvidence>,
    parent: Option<usize>,
}

struct RowEvidence {
    excludes: Option<BTreeSet<String>>,
    witnessed: bool,
}

#[derive(Clone, Copy)]
enum LocalValueTemplate {
    Value,
    NativeReference,
}

pub(super) struct EvidenceScopes {
    pub(super) parents: Vec<Option<usize>>,
    active: Vec<Option<usize>>,
    introduced: Vec<Option<usize>>,
    scopes: Vec<Scope>,
    used_rows: HashMap<ExprId, BTreeSet<u32>>,
    local_values: HashMap<ExprId, LocalValueTemplate>,
    native_templates: HashSet<ExprId>,
    native_prefixes: native_prefix::NativePrefixes,
    table_layouts: table_layouts::TableLayouts,
    table_operands: table_operand::TableOperands,
    empty_table_observers: empty_table_observer::EmptyTableObservers,
    empty_queries: empty_query::EmptyQueries,
    passive_tables: passive_print::PassiveTableUses,
    read_only_tables: read_only_table::ReadOnlyTables,
}

impl EvidenceScopes {
    pub(super) fn derive(source: &HirProgram, bindings: &captura::CapturaBindings) -> Option<Self> {
        let mut parents = vec![None; source.arena.len()];
        let mut binders = Vec::new();
        binders.resize_with(source.arena.len(), || None);
        let mut bind =
            |body: ExprId,
             declared: &Type,
             scheme: Option<&Scheme>,
             arity,
             returned_extension: Option<&CheckedRowSignature<'_>>| {
                let slot = binders.get_mut(body.0)?;
                if slot.is_some() {
                    return None;
                }
                let scalar_classes = scheme
                    .filter(|scheme| scalar_evidence::signature_for(declared, scheme, arity))
                    .map_or_else(Vec::new, |scheme| {
                        scheme
                            .constraints
                            .iter()
                            .filter_map(|constraint| {
                                let Type::Var(variable) = constraint.ty else {
                                    return None;
                                };
                                Some((variable, constraint.class))
                            })
                            .collect()
                    });
                let checked_rows = checked_row_scheme(declared, scheme, arity);
                let checked_rows = returned_extension.or(checked_rows.as_ref());
                let (formal_types, witnessed) =
                    formal_type_evidence(declared, scheme, arity, checked_rows);
                let rows = scheme
                    .into_iter()
                    .flat_map(|scheme| scheme.row_lacks.keys())
                    .map(|&id| {
                        (
                            id,
                            RowEvidence {
                                excludes: checked_rows
                                    .and_then(|checked| checked.scheme.row_lacks.get(&id))
                                    .cloned(),
                                witnessed: witnessed.contains_key(&id),
                            },
                        )
                    })
                    .collect();
                let mut future_formals = Vec::new();
                if scheme.is_none() && declared.find_map(Type::constructor_variable_id).is_none() {
                    future_formals.extend(
                        witnessed
                            .into_iter()
                            .map(|(id, excludes)| (id, excludes.clone())),
                    );
                    for input in formal_argument_types(declared, arity) {
                        input.visit(|part| {
                            if let Type::Record(row) = part {
                                if let Some(id) = row.tail {
                                    let fields = row
                                        .fields
                                        .iter()
                                        .map(|(name, _)| name.clone())
                                        .collect::<BTreeSet<_>>();
                                    if fields.len() == row.fields.len() {
                                        future_formals.push((id, fields));
                                    }
                                }
                            }
                        });
                    }
                }
                *slot = Some((
                    Scope {
                        owner: body,
                        variables: template_variables(declared),
                        scalar_classes,
                        formal_types,
                        rows,
                        parent: None,
                    },
                    scheme.map(|scheme| scheme.vars.clone()),
                    future_formals,
                ));
                Some(())
            };
        let mut value_schemes = HashMap::new();
        let mut local_values = HashMap::new();
        let mut native_templates = HashSet::new();
        let mut generalized_values = HashSet::new();
        let mut returned_extensions = HashMap::new();
        let local_definitions = source.arena.iter().flat_map(|node| {
            let steps = match &node.kind {
                ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } => {
                    steps.as_slice()
                }
                _ => &[],
            };
            steps.iter().filter_map(|step| match step {
                Step::Define(def) => Some(def),
                _ => None,
            })
        });
        let global_definitions = source.groups.iter().flatten().map(|def| (def, true));
        let mut definitions = Vec::new();
        for (def, global) in global_definitions.chain(local_definitions.map(|def| (def, false))) {
            definitions.push(def);
            if NativeCallableContract::open_reference(source, def) {
                native_templates.insert(def.body);
            }
            if def.formals.is_empty() {
                if !def.scheme.vars.is_empty()
                    || !def.scheme.constraints.is_empty()
                    || !def.scheme.row_lacks.is_empty()
                {
                    generalized_values.insert(def.body);
                }
                let closure = scalar_evidence::closure_block(source, def);
                if !global && startup::initializer_template(source, def) {
                    let kind = if scalar_evidence::numeric_reference_definition(
                        def,
                        source.node(def.body),
                    ) {
                        LocalValueTemplate::NativeReference
                    } else {
                        LocalValueTemplate::Value
                    };
                    local_values.insert(def.body, kind);
                    if let Some(returned) = closure {
                        local_values.insert(returned, LocalValueTemplate::Value);
                    }
                }
                if let Some(factory) = scalar_evidence::closure_factory(source, def) {
                    value_schemes.insert(factory.returned, &def.scheme);
                    for &argument in factory.arguments {
                        let node = source.node(argument);
                        if matches!(node.kind, ExprKind::Closure { .. }) {
                            value_schemes.insert(argument, &def.scheme);
                        } else if scalar_evidence::numeric_reference_in_scheme(node, &def.scheme) {
                            // The checked factory retains this reference. Its
                            // eventual invocation still needs a closed instance.
                            local_values.insert(argument, LocalValueTemplate::NativeReference);
                        }
                    }
                } else if let Some(returned) = closure {
                    value_schemes.insert(returned, &def.scheme);
                } else if scalar_evidence::value_definition(source, def)
                    || matches!(source.node(def.body).kind, ExprKind::Closure { .. })
                        && scalar_evidence::open_row_value(source, def)
                {
                    value_schemes.insert(def.body, &def.scheme);
                }
            } else {
                let returned = checked_returned_row_signature(source, def);
                bind(
                    def.body,
                    &def.scheme.ty,
                    Some(&def.scheme),
                    def.formals.len(),
                    returned.as_ref(),
                )?;
                if let Some(returned) = returned {
                    let returned = Rc::new(returned);
                    if let Some(closures) = checked_returned_closures(source, def) {
                        for closure in closures {
                            returned_extensions.insert(closure.origin, Rc::clone(&returned));
                        }
                    }
                    returned_extensions.insert(def.body, returned);
                }
            }
        }
        let mut aliases: HashMap<ExprId, Vec<ExprId>> = HashMap::new();
        let mut symbolic_value_reads: HashMap<ExprId, Vec<ExprId>> = HashMap::new();
        let mut absences = Vec::new();
        let ir = ExecutionIr::from_prepared(source);
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            let mut child = |id: ExprId| {
                if id.0 >= index || parents.get_mut(id.0)?.replace(index).is_some() {
                    return None;
                }
                Some(())
            };
            match &node.kind {
                ExprKind::Call(Target::Builtin(CoreOp::Absent), arguments)
                    if arguments.is_empty()
                        && node.ty.find_map(Type::variable_id).is_some()
                        && crate::hir::NativeKernelSite::admit_generic_value_transport(
                            ir, origin,
                        )
                        .is_some() =>
                {
                    absences.push(origin);
                }
                ExprKind::Call(_, children)
                | ExprKind::Tuple(children)
                | ExprKind::Sequence(children) => {
                    for &id in children {
                        child(id)?;
                    }
                }
                ExprKind::Dictionary(entries) => {
                    for &(key, value) in entries {
                        child(key)?;
                        child(value)?;
                    }
                }
                ExprKind::Record(fields) => {
                    for (_, id) in fields {
                        child(*id)?;
                    }
                }
                ExprKind::Cases {
                    branches,
                    otherwise,
                } => {
                    for &(condition, body) in branches {
                        child(condition)?;
                        child(body)?;
                    }
                    child(*otherwise)?;
                }
                ExprKind::Closure { body, formals } => {
                    child(*body)?;
                    bind(
                        *body,
                        &node.ty,
                        value_schemes.get(&ExprId(index)).copied(),
                        formals.len(),
                        returned_extensions.get(&ExprId(index)).map(Rc::as_ref),
                    )?;
                }
                ExprKind::Pipeline(stages) => {
                    for stage in stages {
                        child(stage.expr)?;
                    }
                }
                ExprKind::Block { steps, tail, .. } | ExprKind::Fallible { steps, tail, .. } => {
                    for step in steps {
                        match step {
                            Step::Define(def) => child(def.body)?,
                            Step::Evaluate { body, .. } => {
                                child(*body)?;
                            }
                        }
                    }
                    if let Some(tail) = tail {
                        child(*tail)?;
                    }
                }
                ExprKind::Raise { payload, .. } => {
                    child(*payload)?;
                }
                ExprKind::Propagate { result, .. } => {
                    child(*result)?;
                }
                ExprKind::Match { value, arms } => {
                    child(*value)?;
                    // A sole wildcard consumes the function value without
                    // publishing or calling it. Keep its evaluation and
                    // charges without requiring an invocation witness.
                    if matches!(arms.as_slice(), [arm]
                        if matches!(arm.pattern.kind, crate::hir::ValuePatternKind::Wildcard))
                        && scalar_evidence::discarded_scalar_reference(source.node(*value))
                    {
                        local_values.insert(*value, LocalValueTemplate::NativeReference);
                    }
                    for arm in arms {
                        child(arm.body)?;
                    }
                }
                ExprKind::Recover { result, arms } => {
                    child(*result)?;
                    for arm in arms {
                        child(arm.body)?;
                    }
                }
                ExprKind::Load(symbol) if node.ty.find_map(Type::variable_id).is_some() => {
                    if let Some(body) = bindings.immutable_value(*symbol) {
                        symbolic_value_reads.entry(body).or_default().push(origin);
                        if source.node(body).ty == node.ty {
                            aliases.entry(body).or_default().push(origin);
                        }
                    }
                }
                ExprKind::Literal(_) | ExprKind::Load(_) | ExprKind::Reference(_) => {}
            }
        }
        let mut active: Vec<Option<usize>> = vec![None; source.arena.len()];
        let mut introduced: Vec<Option<usize>> = vec![None; source.arena.len()];
        let mut scopes: Vec<Scope> = Vec::new();
        let mut closures = Vec::new();
        for index in (0..source.arena.len()).rev() {
            let parent = parents[index].and_then(|parent| active[parent]);
            let enclosing =
                || std::iter::successors(parent, |&i| scopes[i].parent).map(|i| &scopes[i]);
            let binder =
                binders[index]
                    .take()
                    .and_then(|(mut scope, quantified, future_formals)| {
                        // A declaration can fix a future row's exclusions without
                        // proving its layout before an actual argument supplies it.
                        for (variable, fields) in future_formals {
                            if enclosing()
                                .find_map(|parent| parent.rows.get(&variable))
                                .is_some_and(|row| {
                                    !row.witnessed && row.excludes.as_ref() == Some(&fields)
                                })
                            {
                                scope.rows.insert(
                                    variable,
                                    RowEvidence {
                                        excludes: Some(fields),
                                        witnessed: true,
                                    },
                                );
                            }
                        }
                        scope.variables.retain(|variable| {
                            enclosing()
                                .find(|parent| parent.variables.contains(variable))
                                .is_none_or(|parent| {
                                    quantified
                                    .as_ref()
                                    .is_some_and(|own| own.contains(variable))
                                    // A type parameter in the factory's result can
                                    // acquire its first formal witness in the returned closure.
                                    || scope.formal_types.contains(variable)
                                        && !parent.formal_types.contains(variable)
                                })
                        });
                        scope.parent = parent;
                        (!scope.variables.is_empty() || !scope.rows.is_empty()).then_some(scope)
                    });
            active[index] = match binder {
                Some(scope) => {
                    let id = scopes.len();
                    scopes.push(scope);
                    introduced[index] = Some(id);
                    if let Some(closure) = parents[index].filter(|&parent| {
                        matches!(source.arena[parent].kind,
                            ExprKind::Closure { body, .. } if body.0 == index)
                    }) {
                        closures.push((closure, id));
                    }
                    Some(id)
                }
                None => parent,
            };
        }
        let mut result = Self {
            parents,
            active,
            introduced,
            scopes,
            used_rows: HashMap::new(),
            local_values,
            native_templates,
            native_prefixes: Default::default(),
            table_layouts: Default::default(),
            table_operands: Default::default(),
            empty_table_observers: Default::default(),
            empty_queries: Default::default(),
            passive_tables: Default::default(),
            read_only_tables: Default::default(),
        };
        result.native_prefixes = native_prefix::NativePrefixes::derive(
            source,
            bindings,
            &result,
            &definitions,
            &generalized_values,
        );
        let mut table_operands = table_operand::TableOperandProof::new(
            source,
            bindings,
            &result,
            &definitions,
            &symbolic_value_reads,
        );
        let table_layouts = table_layouts::TableLayouts::derive(
            source,
            bindings,
            &result,
            &definitions,
            &aliases,
            &mut table_operands,
        );
        result.table_operands = table_operands.finish();
        result.table_layouts = table_layouts;
        result.read_only_tables =
            read_only_table::ReadOnlyTables::derive(source, bindings, &result, &definitions);
        result.record_value_templates(source, bindings, closures, absences, aliases);
        // Query sources may use a projected table from an authored package
        // of independently checked materializers.
        result.empty_queries = {
            let packages = passive_print::Packages::derive(source, bindings, &result, &definitions);
            empty_query::EmptyQueries::derive(source, bindings, &result, &definitions, |id| {
                result
                    .verified_table_layout(id)
                    .or_else(|| packages.table_kind(id))
            })
        };
        for stage in result.empty_queries.callback_links() {
            if let EmptyQueryCallbackSource::ClosedUnary {
                summary: Some(EmptyQueryMapper::User(factory)),
                summary_closure: Some(body),
                ..
            }
            | EmptyQueryCallbackSource::RetainedUnary {
                summary: Some((_, EmptyQueryMapper::User(factory))),
                summary_closure: Some(body),
                ..
            } = stage.source
            {
                result.read_only_tables.activate_curried(factory, body);
            }
        }
        // Query terminals also produce verified tables that can be packaged
        // and projected before their passive consumers.
        result.record_row_uses(source);
        let packages = passive_print::Packages::derive(source, bindings, &result, &definitions);
        let mut reader_values = HashSet::new();
        let mut read_only_arguments = HashSet::new();
        for (index, node) in source.arena.iter().enumerate() {
            if !matches!(
                node.kind,
                ExprKind::Call(
                    Target::Symbol(_) | Target::Builtin(CoreOp::Apply | CoreOp::ApplyTuple),
                    _,
                )
            ) {
                continue;
            }
            if let Some(call) =
                result
                    .read_only_tables
                    .call(source, bindings, ExprId(index), |id| {
                        result.verified_table_layout(id).is_some()
                            || packages.table_kind(id).is_some()
                    })
            {
                read_only_arguments.extend(call.arguments);
                reader_values.extend(call.values);
            }
        }
        result.passive_tables = packages.authorize(source, bindings, &result, &read_only_arguments);
        result
            .read_only_tables
            .record_calls(read_only_arguments, reader_values);
        result.empty_table_observers = empty_table_observer::EmptyTableObservers::derive(
            source,
            bindings,
            |id| result.verified_table_layout(id),
            |id| result.read_only_tables.native_reads(id),
        );
        Some(result)
    }

    fn record_row_uses(&mut self, source: &HirProgram) {
        if !self
            .scopes
            .iter()
            .any(|scope| scope.rows.values().any(|row| row.witnessed))
        {
            return;
        }
        let callables = source.callable_descriptors();
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            let mut used = self.used_rows.remove(&origin).unwrap_or_default();
            let declared = callables
                .as_ref()
                .and_then(|callables| callables.get(&origin))
                .map(|def| &def.declared);
            for ty in std::iter::once(&node.ty)
                .chain(node.callee_type.as_ref())
                .chain(declared)
            {
                ty.visit(|part| {
                    if let Type::Record(row) = part {
                        if let Some(id) = row
                            .tail
                            .filter(|&id| self.row_exclusions(origin, id).is_some())
                        {
                            used.insert(id);
                        }
                    }
                });
            }
            if used.is_empty() {
                continue;
            }
            if let Some(parent) = self.parents[index].map(ExprId) {
                let carried: Vec<_> = used
                    .iter()
                    .copied()
                    .filter(|&id| self.row_scope(parent, id) == self.row_scope(origin, id))
                    .collect();
                if !carried.is_empty() {
                    self.used_rows.entry(parent).or_default().extend(carried);
                }
            }
            self.used_rows.insert(origin, used);
        }
    }

    fn record_value_templates(
        &mut self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        closures: Vec<(usize, usize)>,
        absences: Vec<ExprId>,
        aliases: HashMap<ExprId, Vec<ExprId>>,
    ) {
        let mut pending = Vec::new();
        for (index, scope) in closures {
            if generic_value_template(&source.arena[index].ty) {
                pending.extend(
                    self.scopes[scope]
                        .variables
                        .iter()
                        .map(|&id| (ExprId(index), id)),
                );
            }
        }
        for origin in absences {
            // Absence carries no value from its element type. The original
            // checked type still travels with this value and its exact aliases.
            pending.extend(
                template_variables(&source.node(origin).ty)
                    .into_iter()
                    .map(|id| (origin, id)),
            );
        }
        let mut retained = HashMap::<ExprId, BTreeSet<u32>>::new();
        while let Some((origin, variable)) = pending.pop() {
            if !retained.entry(origin).or_default().insert(variable) {
                continue;
            }
            if let Some(parent) =
                self.parents[origin.0].filter(|&parent| match &source.arena[parent].kind {
                    ExprKind::Tuple(_)
                    | ExprKind::Record(_)
                    | ExprKind::Sequence(_)
                    | ExprKind::Dictionary(_)
                    | ExprKind::Call(
                        Target::Builtin(CoreOp::Present)
                        | Target::Constructor(_)
                        | Target::Projection(_),
                        _,
                    ) => true,
                    ExprKind::Block {
                        suspended: false,
                        tail: Some(tail),
                        ..
                    } => *tail == origin,
                    ExprKind::Call(Target::Builtin(CoreOp::Apply), args) => {
                        matches!(args.as_slice(), [callee, _] if *callee == origin)
                            && bindings
                                .application_flows(source, origin)
                                .is_some_and(|flows| {
                                    flows
                                        .into_iter()
                                        .flatten()
                                        .all(|flow| flow.bound + 1 < flow.arity)
                                })
                    }
                    _ => false,
                })
            {
                pending.push((ExprId(parent), variable));
            }
            if let Some(aliases) = aliases.get(&origin) {
                pending.extend(aliases.iter().map(|&alias| (alias, variable)));
            }
        }
        for (origin, retained) in retained {
            let ty = &source.node(origin).ty;
            // Check each variable against the enclosing scopes and the
            // producers reached through these value transfers.
            if generic_value_template(ty)
                && template_variables(ty).into_iter().all(|id| {
                    retained.contains(&id)
                        || std::iter::successors(self.active[origin.0], |&i| self.scopes[i].parent)
                            .any(|i| self.scopes[i].variables.contains(&id))
                })
            {
                self.local_values
                    .entry(origin)
                    .or_insert(LocalValueTemplate::Value);
            }
        }
    }

    pub(super) fn register_template(&self, source: &HirProgram, origin: ExprId) -> bool {
        self.local_value(origin) || self.ordinary_template(source, origin)
    }

    fn ordinary_template(&self, source: &HirProgram, origin: ExprId) -> bool {
        let node = source.node(origin);
        // A bare native reference still needs a declaration or lexical
        // evidence unless its contract merely inspects a carrier or stores
        // a checked query and its callbacks.
        if let ExprKind::Reference(Target::Builtin(op)) = node.kind {
            if !op.deferred_query()
                && !matches!(op, CoreOp::QueryMaterialize | CoreOp::QueryProfile)
                && node
                    .ty
                    .find_map(|ty| matches!(ty, Type::Table(_)).then_some(()))
                    .is_none()
                && !matches!((&node.ty, op), (Type::Fun(input, _), CoreOp::Count)
                    if matches!(input.as_ref(), Type::Seq(_)))
            {
                return false;
            }
        }
        generic_value_template(&node.ty)
            || has_residual_row(&node.ty)
                && (ResidualRowEvidence {
                    definition: None,
                    lexical: Some((self, origin)),
                })
                .proves_layout(&[], &node.ty)
    }

    pub(super) fn local_value(&self, origin: ExprId) -> bool {
        self.local_values.contains_key(&origin)
            || self.native_prefixes.retains(origin)
            || self.verified_table_layout(origin).is_some()
            || self.table_operands.retains(origin)
            || self.table_layouts.retains_deferred_extension(origin)
            || self.table_layouts.retains_reference(origin)
            || self.empty_table_observers.retains(origin)
            || self.empty_queries.retains_query(origin)
            || self.empty_queries.table_kind(origin).is_some()
            || self.empty_queries.retains_profile(origin)
            || self.empty_queries.retains_reference(origin)
            || self.passive_tables.retains(origin)
            || self.read_only_tables.retains_value(origin)
    }

    pub(super) fn empty_extension_origin(&self, origin: ExprId) -> bool {
        self.table_layouts.extension(origin)
    }

    pub(super) fn table_materializer_kind(&self, origin: ExprId) -> Option<TableValueKind> {
        self.table_layouts.materializer(origin)
    }

    pub(super) fn table_materializer_kernel(
        &self,
        ir: ExecutionIr<'_>,
        origin: ExprId,
    ) -> Option<super::super::NativeKernelSite> {
        match self.table_materializer_kind(origin)? {
            TableValueKind::Empty => super::super::NativeKernelSite::admit_empty_table(ir, origin),
            TableValueKind::AbsentOptionals => {
                super::super::NativeKernelSite::admit_absent_table(ir, origin)
            }
        }
    }

    pub(super) fn verified_table_layout(&self, origin: ExprId) -> Option<TableValueKind> {
        self.table_layouts
            .value(origin)
            .or_else(|| self.empty_queries.table_kind(origin))
            .or_else(|| self.passive_tables.table_kind(origin))
    }

    pub(super) fn empty_table_materializer(&self, origin: ExprId) -> Option<ExprId> {
        self.table_layouts.materializer_application(origin)
    }

    pub(super) fn empty_table_materializer_reference(&self, origin: ExprId) -> bool {
        self.table_layouts.materializer_reference(origin)
    }

    pub(super) fn empty_query_constructor(
        &self,
        ir: ExecutionIr<'_>,
        origin: ExprId,
    ) -> Option<super::super::NativeKernelSite> {
        empty_query::constructor_kernel(ir, origin, self.empty_queries.constructor(origin)?)
    }

    pub(super) fn empty_query_terminal(
        &self,
        origin: ExprId,
    ) -> Option<empty_query::EmptyQueryPlan> {
        self.empty_queries.terminal(origin)
    }

    pub(super) fn empty_query_callbacks(&self) -> &[EmptyQueryCallbackStage] {
        self.empty_queries.callback_links()
    }

    pub(super) fn empty_query_joins(&self) -> &[EmptyQueryJoin] {
        self.empty_queries.join_links()
    }

    pub(super) fn ordinary_query_links(&self) -> &[OrdinaryQueryLink] {
        self.empty_queries.ordinary_query_links()
    }

    pub(super) fn empty_query_application(
        &self,
        origin: ExprId,
    ) -> Option<empty_query::EmptyQueryApplication> {
        self.empty_queries.application(origin)
    }

    pub(super) fn symbolic_query_return(&self, origin: ExprId) -> Option<EmptyQueryReturn> {
        self.empty_queries.query_return(origin)
    }

    pub(super) fn symbolic_plan_supplier(&self, origin: ExprId) -> bool {
        self.empty_queries.plan_supplier(origin)
    }

    pub(super) fn empty_query_reference(&self, origin: ExprId) -> bool {
        self.empty_queries.reference(origin)
    }

    pub(super) fn retained_query_bundle(&self, origin: ExprId) -> bool {
        self.empty_queries.retains_bundle(origin)
    }

    pub(super) fn table_layout_count(
        &self,
        ir: ExecutionIr<'_>,
        origin: ExprId,
    ) -> Option<super::super::NativeKernelSite> {
        super::super::NativeKernelSite::admit_layout_count(ir, origin, |operand| {
            self.verified_table_layout(operand).is_some()
                || self.read_only_tables.reads(operand)
                || self.table_operands.counts_sequence(origin)
        })
    }

    // The layout certificates select specialized kernels and return checks.
    // Ordinary instructions can instead use a fixed-layout value template.
    // Their operations still need their own exact source and type contracts.
    pub(super) fn requires_table_layout_proof(&self, source: &HirProgram, origin: ExprId) -> bool {
        self.rejects_table_layout_use(origin) && !self.ordinary_template(source, origin)
    }

    pub(super) fn rejects_table_layout_use(&self, origin: ExprId) -> bool {
        self.table_layouts.rejects(origin)
            || self.empty_queries.rejects(origin)
            || self.passive_tables.rejects_read(origin)
            || !self.passive_tables.retains(origin)
                && !self.read_only_tables.retains_argument(origin)
                && (self.table_layouts.rejects_passive_use(origin)
                    || self.empty_queries.rejects_passive_use(origin))
    }

    pub(super) fn closed_table_regions(&self, source: &HirProgram) -> Vec<bool> {
        self.read_only_tables.closed_regions(source, &self.parents)
    }

    pub(super) fn curried_table_summary(&self, factory: ExprId) -> Option<ExprId> {
        self.read_only_tables.curried_summary(factory)
    }

    pub(super) fn closed_table_step(&self, step: &Step, closed: &[bool]) -> bool {
        self.read_only_tables.closed_step(step, closed)
    }

    pub(super) fn passive_table_leaf(&self, origin: ExprId, ty: &Type) -> bool {
        if self.table_layouts.rejects(origin) || self.empty_queries.rejects(origin) {
            return false;
        }
        match ty {
            Type::Table(_) => self.verified_table_layout(origin).is_some(),
            Type::Record(_) => self.empty_queries.retains_profile(origin),
            _ => false,
        }
    }

    pub(super) fn passive_table_sibling(
        &self,
        origin: ExprId,
        node: &super::super::ExprNode,
    ) -> bool {
        self.witnessed_native_operand(origin, &node.ty)
            || matches!(
                &node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::Absent), args) if args.is_empty()
            ) && matches!(
                self.local_values.get(&origin),
                Some(LocalValueTemplate::Value)
            )
    }

    pub(super) fn projected_query_source(
        &self,
        source: &HirProgram,
        parent: ExprId,
        operand: ExprId,
    ) -> bool {
        matches!(&source.node(parent).kind, ExprKind::Call(_, args) if args.last() == Some(&operand))
            && (self.empty_queries.constructor(parent) == Some(CoreOp::QueryFrom)
                || matches!(
                    self.empty_queries.application(parent),
                    Some(EmptyQueryApplication::Source { .. })
                ))
    }

    pub(super) fn empty_extension_return(&self, origin: ExprId) -> Option<ExprId> {
        self.table_layouts.extension_return(origin)
    }

    pub(super) fn deferred_extension(&self, origin: ExprId) -> Option<DeferredExtensionSite> {
        self.table_layouts.deferred_extension(origin)
    }

    pub(super) fn table_materializer_return(&self, origin: ExprId) -> Option<ExprId> {
        self.table_layouts.materializer_return(origin)
    }

    pub(super) fn empty_table_observer(
        &self,
        origin: ExprId,
    ) -> Option<empty_table_observer::EmptyTableObserver> {
        self.empty_table_observers.call(origin)
    }

    pub(super) fn empty_table_observer_reference(&self, origin: ExprId) -> bool {
        self.empty_table_observers.reference(origin)
    }

    pub(super) fn table_operand_return(&self, origin: ExprId) -> Option<TableOperandReturn> {
        self.table_operands.returned(origin)
    }

    pub(super) fn local_native_reference(&self, origin: ExprId) -> bool {
        matches!(
            self.local_values.get(&origin),
            Some(LocalValueTemplate::NativeReference)
        )
    }

    pub(super) fn native_template(&self, origin: ExprId) -> bool {
        self.native_templates.contains(&origin) || self.empty_queries.limit_reference(origin)
    }

    pub(super) fn native_templates(&self) -> impl Iterator<Item = ExprId> + '_ {
        self.native_templates.iter().copied()
    }

    pub(super) fn witnessed_native_operand(&self, origin: ExprId, ty: &Type) -> bool {
        ty.find_map(|part| match part {
            Type::Record(row) => row.tail.and_then(|id| {
                (!self.row_exclusions(origin, id).is_some_and(|excludes| {
                    row.fields.iter().all(|(name, _)| excludes.contains(name))
                }))
                .then_some(())
            }),
            Type::Var(id) => (!self.formal_type(origin, *id)).then_some(()),
            _ => part.constructor_variable_id().map(|_| ()),
        })
        .is_none()
    }

    pub(super) fn native_prefix_site(&self, origin: ExprId) -> Option<NativePrefixSite> {
        self.native_prefixes
            .site(origin)
            .or_else(|| self.empty_queries.limit_prefix(origin))
    }

    pub(super) fn native_prefix_return(&self, origin: ExprId, callee: Callee) -> Option<ExprId> {
        if !matches!(callee, Callee::Direct(_)) {
            return None;
        }
        self.native_prefixes
            .prefix_template(origin)
            .or_else(|| self.empty_queries.sort_factory_call(origin))
    }

    pub(super) fn checked_native_prefix_return(
        &self,
        source: &HirProgram,
        def: &Definition,
    ) -> bool {
        self.native_prefixes.checked_return(source, def)
            || self.empty_queries.sort_factory(def.body)
    }

    pub(super) fn predicate_return(&self, origin: ExprId) -> Option<ExprId> {
        self.native_prefixes.predicate_return(origin)
    }

    /// A reused numeric variable ID gets its authority from its nearest binder.
    pub(super) fn scalar_permits(&self, body: ExprId, variable: u32, required: Class) -> bool {
        let mut current = self.active.get(body.0).copied().flatten();
        while let Some(index) = current {
            let scope = &self.scopes[index];
            if scope.variables.contains(&variable) {
                return scope
                    .scalar_classes
                    .iter()
                    .any(|&(id, class)| id == variable && class.entails(required));
            }
            current = scope.parent;
        }
        false
    }

    pub(super) fn formal_type(&self, body: ExprId, variable: u32) -> bool {
        std::iter::successors(self.active[body.0], |&i| self.scopes[i].parent)
            .map(|i| &self.scopes[i])
            .find(|scope| scope.variables.contains(&variable))
            .is_some_and(|scope| scope.formal_types.contains(&variable))
    }

    pub(super) fn row_exclusions(&self, body: ExprId, row: u32) -> Option<&BTreeSet<String>> {
        let scope = self.row_scope(body, row)?;
        let evidence = self.scopes[scope].rows.get(&row)?;
        evidence.excludes.as_ref().filter(|_| evidence.witnessed)
    }

    fn row_scope(&self, body: ExprId, row: u32) -> Option<usize> {
        std::iter::successors(self.active[body.0], |&i| self.scopes[i].parent)
            .find(|&i| self.scopes[i].rows.contains_key(&row))
    }

    pub(super) fn inherited(
        &self,
        body: ExprId,
        callable: bool,
        residual_rows: bool,
    ) -> Option<Vec<TypeEvidenceCapture>> {
        let mut seen = BTreeSet::new();
        let mut seen_rows = BTreeSet::new();
        let mut current = *self.active.get(body.0)?;
        if callable {
            if let Some(index) = *self.introduced.get(body.0)? {
                let scope = self.scopes.get(index)?;
                seen.extend(scope.variables.iter().copied());
                seen_rows.extend(scope.rows.keys().copied());
                current = scope.parent;
            }
        }
        let mut captures = Vec::new();
        while let Some(index) = current {
            let scope = self.scopes.get(index)?;
            for &variable in &scope.variables {
                if seen.insert(variable)
                    && !self
                        .table_layouts
                        .omits_ordinary_capture(body, scope.owner, variable)
                    && !self
                        .read_only_tables
                        .omits_capture(body, scope.owner, variable)
                {
                    captures.push(TypeEvidenceCapture {
                        owner: scope.owner,
                        variable,
                        kind: TypeEvidenceKind::Type,
                    });
                }
            }
            if residual_rows {
                for (&variable, row) in &scope.rows {
                    if seen_rows.insert(variable)
                        && row.witnessed
                        && self
                            .used_rows
                            .get(&body)
                            .is_some_and(|rows| rows.contains(&variable))
                    {
                        captures.push(TypeEvidenceCapture {
                            owner: scope.owner,
                            variable,
                            kind: TypeEvidenceKind::Row,
                        });
                    }
                }
            }
            current = scope.parent;
        }
        captures.sort_unstable_by_key(|capture| (capture.variable, capture.kind));
        Some(captures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_evidence_distinguishes_reused_numeric_ids_in_fresh_lexical_binders() {
        let source = r#"
factory(x:~a):z -> z | num ~a := =>
    local(y:~b):~b := y
    \z -> @ (\unused -> z) (local "inner")
!^ =>
    ! print (@ (factory 7z) 5z)
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let mut raw = prepared.hir().clone();
        let outer = raw.groups[0][0].scheme.vars[0];
        let (inner, inner_body) = raw
            .arena
            .iter()
            .find_map(|node| match &node.kind {
                ExprKind::Block { steps, .. } => steps.iter().find_map(|step| match step {
                    Step::Define(def) if !def.formals.is_empty() => {
                        Some((def.scheme.vars[0], def.body))
                    }
                    _ => None,
                }),
                _ => None,
            })
            .unwrap();
        assert_ne!(outer, inner);
        let replace = |ty: &Type| {
            Type::instantiate_templates(std::slice::from_ref(ty), &[inner], &[Type::Var(outer)])
                .unwrap()
                .pop()
                .unwrap()
        };
        for node in &mut raw.arena {
            node.ty = replace(&node.ty);
            node.callee_type = node.callee_type.as_ref().map(replace);
            if let ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } = &mut node.kind
            {
                for step in steps {
                    if let Step::Define(def) = step {
                        def.scheme.ty = replace(&def.scheme.ty);
                        for variable in &mut def.scheme.vars {
                            if *variable == inner {
                                *variable = outer;
                            }
                        }
                    }
                }
            }
        }
        ExecutionIr::admit(&raw).expect("ordinary quantified IDs are local to their binder");
        let scopes =
            EvidenceScopes::derive(&raw, &captura::CapturaBindings::new(&raw, true)).unwrap();
        assert!(scopes.scalar_permits(raw.groups[0][0].body, outer, Class::Num));
        assert!(!scopes.scalar_permits(inner_body, outer, Class::Num));
        for optimize in [false, true] {
            for backend in [crate::ExecutionBackend::Hir, crate::ExecutionBackend::Vm] {
                let output = backend
                    .during(|| {
                        crate::hir_eval::run_with_options(
                            &raw,
                            crate::RuntimeOptions {
                                optimize,
                                ..Default::default()
                            },
                        )
                    })
                    .unwrap();
                assert_eq!(output.stdout, "5\n");
                assert_eq!(output.status, 0);
            }
        }
    }

    #[test]
    fn inherited_evidence_rederives_exact_binder_ids_and_overlapping_signature_authority() {
        let source =
            include_str!("../../../../tests/fixtures/consummatio/inherited-evidence-closures.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let admit = || lower::actions(ir).expect("checked inherited evidence lowers");
        let image = admit();
        verify::module(ir, &image).unwrap();
        let index = image
            .functions
            .iter()
            .position(|function| {
                function
                    .inherited
                    .iter()
                    .any(|capture| function.variables.contains(&capture.variable))
            })
            .expect("captured outer variable also present in residual signature");
        let original = &image.functions[index];
        let capture = original.inherited[0];
        let foreign = image
            .functions
            .iter()
            .find_map(|function| {
                function
                    .inherited
                    .iter()
                    .copied()
                    .find(|candidate| candidate.owner != capture.owner)
            })
            .expect("different generic factory source binder");
        for alteration in 0..4 {
            let mut changed = admit();
            let inherited = &mut changed.functions[index].inherited;
            match alteration {
                0 => inherited[0].variable = u32::MAX,
                1 => inherited[0].owner = foreign.owner,
                2 => *inherited = Box::new([]),
                3 => inherited[0].owner = ExprId(usize::MAX),
                _ => unreachable!(),
            }
            assert!(
                verify::module(ir, &changed).is_err(),
                "accepted forged inheritance {alteration}"
            );
        }
    }

    #[test]
    fn inherited_residual_rows_require_the_exact_owner_and_capture_kind() {
        let source = r#"<< query
build(rows:#.{x:z, | ~r}):n -> n :=
    \cap -> # (query.run (query.limit cap (query.from rows)))
unrelated(rows:#.{x:z, | ~r}):n -> n := \cap -> cap
!^ =>
    ! print (@ (build #[.{x := 1z, extra := "a"}]) 1n)
    ! print (@ (unrelated #[.{x := 1z, extra := "a"}]) 1n)
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut owners = ir.program().groups.iter().flatten();
        let owner = owners.next().unwrap();
        let unrelated = owners.next().unwrap();
        let variable = *owner.scheme.row_lacks.keys().next().unwrap();
        let admit = || lower::actions_with_seeded_choices(ir).expect("residual evidence lowers");
        let image = admit();
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let (index, function) = image
            .functions
            .iter()
            .enumerate()
            .find(|(_, function)| function.origin == Origin::Anonymous(owner.body))
            .unwrap();
        assert!(
            function.variables.is_empty(),
            "no residual in the returned callable signature"
        );
        assert_eq!(
            function.inherited.as_ref(),
            &[TypeEvidenceCapture {
                owner: owner.body,
                variable,
                kind: TypeEvidenceKind::Row
            }]
        );
        assert!(image.functions.iter().any(|function| {
            function.origin == Origin::Anonymous(unrelated.body) && function.inherited.is_empty()
        }));
        for alteration in 0..4 {
            let mut image = admit();
            let inherited = &mut image.functions[index].inherited;
            match alteration {
                0 => inherited[0].kind = TypeEvidenceKind::Type,
                1 => inherited[0].variable = u32::MAX,
                2 => inherited[0].owner = unrelated.body,
                3 => *inherited = Box::new([]),
                _ => unreachable!(),
            }
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
    }

    #[test]
    fn a_future_row_is_captured_from_the_callee_that_receives_its_formal() {
        let source = r#"<< df
build(left:#.{x:z, | ~r}):#.{y:s, | ~s} -> n -> n :=
    \incoming -> \cap -> # (@@ &df.cross (left, @ (@ &df.take cap) incoming))
!^ =>
    ! print (@ (@ (build #[.{x := 1z, note := "a"}]) #[.{y := "ok", flag := 1b}]) 1n)
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let program = ir.program();
        let definition = &program.groups[0][0];
        let ExprKind::Closure { body: incoming, .. } = program.node(definition.body).kind else {
            panic!("expected the future row's callable");
        };
        let ExprKind::Closure {
            body: consuming, ..
        } = program.node(incoming).kind
        else {
            panic!("expected the inner callable that consumes both rows");
        };
        let (&future, excludes) = definition
            .scheme
            .row_lacks
            .iter()
            .find(|(_, excludes)| excludes.contains("y"))
            .unwrap();
        let scopes = |program| {
            EvidenceScopes::derive(program, &captura::CapturaBindings::new(program, true)).unwrap()
        };
        let evidence = scopes(program);
        assert!(evidence.row_exclusions(definition.body, future).is_none());
        assert_eq!(evidence.row_exclusions(incoming, future), Some(excludes));
        let admit = || lower::actions_with_seeded_choices(ir).expect("future row is witnessed");
        let image = admit();
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let index = image
            .functions
            .iter()
            .position(|f| f.origin == Origin::Anonymous(incoming))
            .unwrap();
        let selected = image.functions[index]
            .inherited
            .iter()
            .position(|capture| capture.variable == future)
            .unwrap();
        assert_eq!(
            image.functions[index].inherited[selected],
            TypeEvidenceCapture {
                owner: incoming,
                variable: future,
                kind: TypeEvidenceKind::Row
            },
        );
        assert!(evidence
            .inherited(consuming, true, true)
            .unwrap()
            .iter()
            .any(
                |capture| capture.owner == definition.body && capture.kind == TypeEvidenceKind::Row
            ));
        let mut forged = admit();
        forged.functions[index].inherited[selected].owner = definition.body;
        assert!(verify::module_with_seeded_choices(ir, &forged).is_err());

        let mut forged = program.clone();
        forged.groups[0][0]
            .scheme
            .row_lacks
            .get_mut(&future)
            .unwrap()
            .insert("unwitnessed".into());
        assert!(scopes(&forged).row_exclusions(incoming, future).is_none());
    }

    #[test]
    fn a_future_extension_row_stays_unwitnessed_until_its_table_formal() {
        for source in [
            r#"<< df
build(labels:[s]):#.{id:z, | ~r} -> #.{id:z, label:s, | ~r} :=
    \rows -> df.extend .{label := labels} (df.take 1n rows)
"#,
            r#"<< df
build(labels:[s]):(?#.{id:z, | ~r}, ()) -> ?#.{id:z, label:s, | ~r} :=
    \bundle -> ?1 (df.extend .{label := labels} (?! (.1 bundle)))
"#,
        ] {
            let syntax = crate::parser::parse(source).unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let program = prepared.hir();
            let definition = &program.groups[0][0];
            let ExprKind::Closure { body, .. } = program.node(definition.body).kind else {
                unreachable!()
            };
            let (&tail, excludes) = definition.scheme.row_lacks.iter().next().unwrap();
            let scopes = |program| {
                EvidenceScopes::derive(program, &captura::CapturaBindings::new(program, true))
                    .unwrap()
            };
            let evidence = scopes(program);
            assert!(evidence.row_exclusions(definition.body, tail).is_none());
            assert_eq!(evidence.row_exclusions(body, tail), Some(excludes));

            let mut forged = program.clone();
            let labels = forged.groups[0][0].scheme.row_lacks.get_mut(&tail).unwrap();
            assert!(labels.remove("label"));
            labels.insert("different".into());
            assert!(scopes(&forged).row_exclusions(body, tail).is_none());
        }
    }
}
