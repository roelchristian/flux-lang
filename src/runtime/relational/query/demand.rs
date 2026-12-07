//! Immutable-plan, move-only query demand. Reference execution runs each
//! request synchronously; an admitted driver can put the matching pending
//! packet on its own return stack instead. Neither path replays a stage.
pub(in crate::hir_eval) use super::barriers::Demand;
use super::*;
use crate::{
    hir::executable::{
        equivalent_type, equivalent_value_template, EmptyQueryCallbackSource,
        EmptyQueryCallbackStage, EmptyQueryPlan, QueryPlanAnchor, QueryTableClass, TableValueKind,
    },
    types::Prim,
};
use std::num::NonZeroUsize;

use crate::hir::executable::QUERY_DEMAND_PLAN_LIMIT as OWNED_BARRIERS;

pub(in crate::hir_eval) type CallbackProof<'a> = dyn FnMut(&V, &Type, Span) -> bool + 'a;

mod closed_suffix;

#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(u8)]
enum Protocol {
    Barriers,
    Distinct,
    GenericUnary,
    GenericGraph,
    SymbolicUnary,
}

impl Protocol {
    fn generic(self) -> bool {
        matches!(
            self,
            Self::GenericUnary | Self::GenericGraph | Self::SymbolicUnary
        )
    }
}

/// Pure preflight and memory admission are distinct. A driver can reject the
/// known plan before terminal work, then make the normal terminal charge
/// before opening the same ticket. Preflight never enters user code.
pub(in crate::hir_eval) struct Ticket {
    input: Child,
    owned_extent: Option<NonZeroUsize>,
    owned_values: NonZeroUsize,
    protocol: Protocol,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SymbolicStage {
    Limit,
    Rows(QueryTableClass),
    Join([QueryTableClass; 2]),
    ClosedUnary {
        input: QueryTableClass,
        curried_summary: bool,
    },
    Reshape {
        input: QueryTableClass,
        output: QueryTableClass,
        preserves_input: bool,
    },
}

/// Ordered execution tags derived while proving the live unary spine. They
/// fit in bounded stack storage until `open` seeds the ordinary cursor.
pub(in crate::hir_eval) struct SymbolicTicket {
    ticket: Ticket,
    entries: SymbolicEntries,
}

type UnaryStages = [SymbolicStage; resources::DEPTH_CEILING as usize];

// Keep unary tags on the stack to preserve their existing memory limits.
#[allow(clippy::large_enum_variant)]
enum SymbolicEntries {
    Unary(UnaryStages),
    Graph(Rc<graph::SymbolicGraph>),
}

pub(super) struct VerifiedReshape {
    owner: Child,
    input: QueryTableClass,
    output: QueryTableClass,
    preserves_input: bool,
}

impl VerifiedReshape {
    pub(super) fn owner(&self) -> &Child {
        &self.owner
    }

    pub(super) fn output(&self) -> QueryTableClass {
        self.output
    }

    pub(super) fn accepts_input(&self, eval: &Eval<'_>, table: &Table, row: &Type) -> bool {
        matching_barrier_input(eval, table, row, self.input)
    }

    pub(super) fn preserves_input(&self) -> bool {
        self.preserves_input
    }
}

impl Ticket {
    /// Find the first stage that needs graph admission.
    /// Schema and callable admission remain separate.
    pub(in crate::hir_eval) fn requires_graph(input: &Rc<Query>) -> bool {
        let mut node = input;
        let mut remaining = usize::from(input.depth);
        for _ in 0..resources::DEPTH_CEILING {
            if remaining == 0 || usize::from(node.depth) != remaining {
                return false;
            }
            match &node.kind {
                Plan::Source(_) => return false,
                Plan::Limit(_, child)
                | Plan::Distinct(child)
                | Plan::Project(_, child)
                | Plan::Filter(_, child)
                | Plan::Sort(_, _, child)
                | Plan::Reshape(_, child)
                | Plan::Window(_, child) => {
                    node = child;
                    remaining -= 1;
                    continue;
                }
                Plan::Join { .. } | Plan::Aggregate(..) => return true,
            }
        }
        false
    }

    /// Supplying a checker requests the strict cohort: Source, Limit, and
    /// closed whole-table barriers, whose actual callback identities the
    /// caller must prove. An absent checker is for the reference driver only.
    pub(in crate::hir_eval) fn prepare(
        input: &Rc<Query>,
        check_callback: Option<&mut CallbackProof<'_>>,
    ) -> Option<Self> {
        let owned_extent = match check_callback {
            Some(check) => Some(admit(input, check, false)?),
            None => None,
        };
        Some(Self {
            input: input.clone(),
            owned_extent,
            owned_values: NonZeroUsize::MIN,
            protocol: Protocol::Barriers,
        })
    }

    /// A closed Distinct terminal admits no callback stage at all. Its
    /// exact unary extent is checked by the same compact-reservation proof.
    pub(in crate::hir_eval) fn prepare_distinct(input: &Rc<Query>, row: &Type) -> Option<Self> {
        if &input.row != row {
            return None;
        }
        let extent = admit(input, &mut |_, _, _| false, true)?;
        Some(Self {
            input: input.clone(),
            owned_extent: Some(extent),
            owned_values: NonZeroUsize::MIN,
            protocol: Protocol::Distinct,
        })
    }

    /// Generic callable coverage does not prove a native plan protocol.
    /// Reconstruct every live unary node, layout and retained callback before
    /// opening storage or consuming any table. Unsupported stages stay explicit.
    pub(in crate::hir_eval) fn prepare_generic(
        input: &Rc<Query>,
        row: &Type,
        program: &crate::hir::HirProgram,
        check: &mut CallbackProof<'_>,
    ) -> Option<Self> {
        if !equivalent_value_template(program, &input.row, row) {
            return None;
        }
        let extent = admit_generic(input, program, check)?;
        Some(Self {
            input: input.clone(),
            owned_extent: Some(extent),
            owned_values: NonZeroUsize::MIN,
            protocol: Protocol::GenericUnary,
        })
    }

    /// Recheck every stage from the terminal to the exact symbolic Source.
    /// Class changes are admitted only at their checked callback or zero Limit.
    pub(in crate::hir_eval) fn prepare_symbolic_plan(
        input: &Rc<Query>,
        row: &Type,
        authored_row: &Type,
        source_span: Span,
        proof: EmptyQueryPlan,
        program: &crate::hir::HirProgram,
        link: impl Fn(crate::hir::ExprId) -> Option<EmptyQueryCallbackStage>,
    ) -> Option<SymbolicTicket> {
        let kind = proof.anchor.table_kind()?;
        let (source, stages) =
            checked_symbolic_spine(input, row, proof, (1, kind.into()), program, &link)?;
        checked_symbolic_source(source, authored_row, source_span, proof.anchor, program).then(
            || SymbolicTicket {
                ticket: Self {
                    input: input.clone(),
                    owned_extent: NonZeroUsize::new(proof.depth),
                    owned_values: NonZeroUsize::MIN,
                    protocol: Protocol::SymbolicUnary,
                },
                entries: SymbolicEntries::Unary(stages),
            },
        )
    }

    pub(in crate::hir_eval) fn prepare_verified_symbolic(
        input: &Rc<Query>,
        row: &Type,
        proof: EmptyQueryPlan,
        program: &crate::hir::HirProgram,
        image: &crate::hir::executable::ExecutableModule,
        check: Option<&mut CallbackProof<'_>>,
    ) -> R<Option<SymbolicTicket>> {
        match proof.anchor {
            QueryPlanAnchor::Join => {
                graph::prepare_symbolic(input, row, proof, program, image, check)
            }
            QueryPlanAnchor::Table(_) | QueryPlanAnchor::MaterializedTable(_) => {
                let Some((authored_row, span)) = authored_symbolic_source(program, proof.source)
                else {
                    return Ok(None);
                };
                Ok(Self::prepare_symbolic_plan(
                    input,
                    row,
                    authored_row,
                    span,
                    proof,
                    program,
                    |id| image.empty_query_callback(id),
                ))
            }
        }
    }

    /// Reference and Preview retain their existing reservation policy, even
    /// when Preview owns a cursor through an independently proved ticket.
    pub(in crate::hir_eval) fn open(self, span: Span) -> R<Cursor> {
        let depth = usize::from(self.input.depth);
        self.open_with_capacity(span, 2 * depth, depth)
    }

    /// Only the strict VM caller selects the compact owned reservation.
    pub(in crate::hir_eval) fn open_compact_owned(self, span: Span) -> R<Cursor> {
        let extent = self
            .owned_extent
            .ok_or_else(|| invariant(span, "compact query cursor requires a proved plan"))?;
        let values = self.owned_values.get();
        self.open_with_capacity(span, extent.get(), values)
    }

    fn open_with_capacity(
        self,
        span: Span,
        task_capacity: usize,
        value_capacity: usize,
    ) -> R<Cursor> {
        let tasks_memory =
            resources::reserve_for::<Visit>(task_capacity).map_err(|why| error(span, why))?;
        let values_memory =
            resources::reserve_for::<V>(value_capacity).map_err(|why| error(span, why))?;
        let mut tasks = Vec::new();
        let mut values = Vec::new();
        let allocation = |_| error(span, "cannot allocate query execution stack");
        tasks.try_reserve_exact(task_capacity).map_err(allocation)?;
        values
            .try_reserve_exact(value_capacity)
            .map_err(allocation)?;
        tasks.push(Visit::Enter(self.input));
        Ok(Cursor {
            tasks,
            values,
            owned: self.owned_extent.is_some(),
            protocol: self.protocol,
            _tasks: tasks_memory,
            _values: values_memory,
        })
    }
}

fn checked_symbolic_spine<'a>(
    input: &'a Child,
    row: &Type,
    proof: EmptyQueryPlan,
    (anchor_depth, anchor_class): (usize, QueryTableClass),
    program: &crate::hir::HirProgram,
    link: &impl Fn(crate::hir::ExprId) -> Option<EmptyQueryCallbackStage>,
) -> Option<(&'a Child, UnaryStages)> {
    use crate::hir::executable::signature_instance_in;

    let depth = proof.depth;
    let same_row = |left: &Type, right: &Type| {
        signature_instance_in(Some(program), left, right)
            && signature_instance_in(Some(program), right, left)
    };
    if usize::from(input.depth) != depth
        || input.depth > resources::limits().max_depth
        || depth > usize::from(resources::DEPTH_CEILING)
        || !(1..=depth).contains(&anchor_depth)
        || !same_row(row, &input.row)
    {
        return None;
    }
    let checked_link = |origin| link(origin).filter(|stage| stage.origin == origin);
    let mut pending = match proof.last_callback {
        Some(origin) => Some(checked_link(origin).filter(|stage| stage.depth <= depth)?),
        None => None,
    };
    let mut output_class = proof.output_class;
    let mut zero_limit = proof.zero_limit_depth;
    let mut stages = [SymbolicStage::Limit; resources::DEPTH_CEILING as usize];
    let mut node = input;
    for remaining in (anchor_depth + 1..=depth).rev() {
        if output_class == QueryTableClass::Closed && !closed_row(&node.row) {
            return None;
        }
        let child = if let Some(stage) = pending.filter(|stage| stage.depth == remaining) {
            if zero_limit.is_some() || stage.output_class != output_class {
                return None;
            }
            let (child, execution) = match stage.source {
                EmptyQueryCallbackSource::Reshape { preserves_input } => (
                    checked_symbolic_reshape(node, stage, program, same_row, preserves_input)?,
                    SymbolicStage::Reshape {
                        input: stage.input_class,
                        output: stage.output_class,
                        preserves_input,
                    },
                ),
                EmptyQueryCallbackSource::ClosedUnary {
                    operation,
                    summary,
                    summary_closure,
                } => (
                    closed_suffix::check(
                        node,
                        stage,
                        operation,
                        summary,
                        summary_closure,
                        program,
                    )?,
                    SymbolicStage::ClosedUnary {
                        input: stage.input_class,
                        curried_summary: summary_closure.is_some(),
                    },
                ),
                EmptyQueryCallbackSource::RetainedUnary {
                    reference,
                    preserves_input,
                    summary,
                    summary_closure,
                    ..
                } => {
                    let crate::hir::ExprKind::Reference(crate::hir::Target::Builtin(operation)) =
                        program.node(reference).kind
                    else {
                        return None;
                    };
                    match operation {
                        CoreOp::QueryReshape => (
                            checked_symbolic_reshape(
                                node,
                                stage,
                                program,
                                same_row,
                                preserves_input,
                            )?,
                            SymbolicStage::Reshape {
                                input: stage.input_class,
                                output: stage.output_class,
                                preserves_input,
                            },
                        ),
                        CoreOp::QuerySelect | CoreOp::QueryFilter => (
                            checked_symbolic_mapper(node, stage, program, same_row)?,
                            SymbolicStage::Rows(stage.input_class),
                        ),
                        _ => (
                            closed_suffix::check(
                                node,
                                stage,
                                operation,
                                summary.map(|(_, mapper)| mapper),
                                summary_closure,
                                program,
                            )?,
                            SymbolicStage::ClosedUnary {
                                input: stage.input_class,
                                curried_summary: summary_closure.is_some(),
                            },
                        ),
                    }
                }
                _ => (
                    checked_symbolic_mapper(node, stage, program, same_row)?,
                    SymbolicStage::Rows(stage.input_class),
                ),
            };
            stages[remaining - 1] = execution;
            pending = match stage.previous {
                Some(origin) => Some(checked_link(origin).filter(|prior| prior.depth < remaining)?),
                None => None,
            };
            output_class = stage.input_class;
            zero_limit = stage.zero_limit_depth;
            child
        } else {
            let Plan::Limit(count, child) = &node.kind else {
                return None;
            };
            if !same_row(&node.row, &child.row) || !Rc::ptr_eq(node.schema(), child.schema()) {
                return None;
            }
            if zero_limit.is_some_and(|depth| depth.get() == remaining) {
                let upstream = pending.map_or(anchor_class, |stage| stage.output_class);
                if output_class != QueryTableClass::Empty
                    || upstream == QueryTableClass::Empty
                    || crate::hir_eval::exact_index(count) != Ok(0)
                {
                    return None;
                }
                output_class = upstream;
                zero_limit = None;
            }
            child
        };
        if usize::from(child.depth) != remaining - 1 {
            return None;
        }
        node = child;
    }
    (pending.is_none() && zero_limit.is_none() && output_class == anchor_class)
        .then_some((node, stages))
}

fn authored_symbolic_source(
    program: &crate::hir::HirProgram,
    origin: crate::hir::ExprId,
) -> Option<(&Type, Span)> {
    use crate::{
        core::operation::Operation,
        hir::{executable::equivalent_type, ExecutionIr, ExprKind, Target},
    };

    let source = program.arena.get(origin.0)?;
    let authored_row = source.ty.query_row()?;
    let valid_source = match &source.kind {
        ExprKind::Call(Target::Builtin(CoreOp::QueryFrom), args) => {
            let ir = ExecutionIr::from_prepared(program);
            matches!(args.as_slice(), [table] if matches!(&program.node(*table).ty,
                Type::Table(row) if equivalent_type(row, authored_row)))
                && matches!(&source.evidence, Some(Operation::Builtin(name)) if name == "query.from")
                && ir.kernel_call(origin).is_some_and(|call| {
                    call.operation() == CoreOp::QueryFrom && call.lift().is_none()
                })
        }
        ExprKind::Call(Target::Builtin(CoreOp::Apply), args) => {
            matches!(&source.evidence, Some(Operation::Builtin(name)) if name == "@")
                && matches!(args.as_slice(), [_, table] if matches!(&program.node(*table).ty,
                    Type::Table(row) if equivalent_type(row, authored_row)))
        }
        _ => false,
    };
    if !valid_source || source.lift_mode.is_some() || source.callee_type.is_some() {
        return None;
    }
    Some((authored_row, source.span))
}

fn checked_symbolic_source(
    node: &Query,
    authored_row: &Type,
    source_span: Span,
    anchor: QueryPlanAnchor,
    program: &crate::hir::HirProgram,
) -> bool {
    use crate::hir::executable::signature_instance_in;

    let Plan::Source(table) = &node.kind else {
        return false;
    };
    node.span == source_span
        && Rc::ptr_eq(table.schema(), node.schema())
        && signature_instance_in(Some(program), authored_row, &node.row)
        && table.matches_schema_instance(program, &node.row)
        && match anchor {
            QueryPlanAnchor::Table(TableValueKind::Empty)
            | QueryPlanAnchor::MaterializedTable(TableValueKind::Empty) => table.len() == 0,
            QueryPlanAnchor::Table(TableValueKind::AbsentOptionals) => {
                table.matches_absent_optionals(authored_row)
            }
            QueryPlanAnchor::MaterializedTable(TableValueKind::AbsentOptionals) => {
                table.len() == 0 || table.matches_absent_optionals(authored_row)
            }
            QueryPlanAnchor::Join => false,
        }
}

impl SymbolicTicket {
    pub(in crate::hir_eval) fn open(self, span: Span) -> R<Cursor> {
        self.open_with_policy(span, false)
    }

    pub(in crate::hir_eval) fn open_compact_owned(self, span: Span) -> R<Cursor> {
        self.open_with_policy(span, true)
    }

    fn open_with_policy(self, span: Span, compact: bool) -> R<Cursor> {
        let Self { ticket, entries } = self;
        let mut cursor = if compact {
            ticket.open_compact_owned(span)?
        } else {
            ticket.open(span)?
        };
        let Some(Visit::Enter(mut node)) = cursor.tasks.pop() else {
            return Err(invariant(span, "symbolic query lost its initial cursor"));
        };
        let stages = match entries {
            SymbolicEntries::Unary(stages) => stages,
            SymbolicEntries::Graph(graph) => {
                cursor.tasks.push(Visit::EnterGraph(node, graph));
                return Ok(cursor);
            }
        };
        loop {
            if matches!(node.kind, Plan::Source(_)) {
                cursor.tasks.push(Visit::Enter(node));
                return Ok(cursor);
            }
            if resources::optimized() {
                if let Plan::Filter(_, project) = &node.kind {
                    if let Plan::Project(_, source) = &project.kind {
                        let SymbolicStage::Rows(input) = stages[usize::from(project.depth) - 1]
                        else {
                            return Err(invariant(node.span, "symbolic query lost its projection"));
                        };
                        cursor.tasks.push(Visit::SymbolicFilterProject {
                            filter: node.clone(),
                            project_input: input,
                        });
                        node = source.clone();
                        continue;
                    }
                }
            }
            let [Some(child), None] = node.kind.children() else {
                return Err(invariant(node.span, "symbolic query lost its unary input"));
            };
            let execution = stages[usize::from(node.depth) - 1];
            cursor
                .tasks
                .push(Visit::Execute(node.clone(), Some(execution)));
            node = child.clone();
        }
    }
}

fn closed_row(row: &Type) -> bool {
    row.find_map(Type::variable_id).is_none()
        && row.find_map(Type::constructor_variable_id).is_none()
}

fn checked_symbolic_reshape<'a>(
    node: &'a Query,
    stage: EmptyQueryCallbackStage,
    program: &crate::hir::HirProgram,
    same_row: impl Fn(&Type, &Type) -> bool,
    preserves_input: bool,
) -> Option<&'a Child> {
    use crate::hir::{executable::signature_instance_in, ExecutionIr};
    use crate::hir_eval::value::Function;

    let Plan::Reshape(mapper, child) = &node.kind else {
        return None;
    };
    let (Type::Fun(input, output), V::Fun(function)) = (&mapper.ty, &mapper.callback) else {
        return None;
    };
    let (Type::Table(before), Type::Table(after)) = (input.as_ref(), output.as_ref()) else {
        return None;
    };
    let (
        Some(crate::hir::executable::EmptyQueryMapper::User(body)),
        Function::User { descriptor, .. },
    ) = (stage.mapper, &function.code)
    else {
        return None;
    };
    let origin = program.node(stage.origin);
    let argument = match stage.source {
        EmptyQueryCallbackSource::RetainedUnary {
            input, callback, ..
        } => {
            if !same_row(program.node(input).ty.query_row()?, &child.row) {
                return None;
            }
            callback?
        }
        _ => {
            let call = ExecutionIr::from_prepared(program).kernel_call(stage.origin)?;
            let [argument, _] = call.operands() else {
                return None;
            };
            if call.operation() != CoreOp::QueryReshape
                || call.lift().is_some()
                || origin.callee_type.is_some()
                || !matches!(&origin.evidence,
                    Some(crate::core::operation::Operation::Builtin(name)) if name == "query.reshape")
            {
                return None;
            }
            *argument
        }
    };
    (origin.span == node.span
        && same_row(origin.ty.query_row()?, &node.row)
        && same_row(before, &child.row)
        && same_row(after, &node.row)
        && (!preserves_input || stage.input_class == stage.output_class && same_row(before, after))
        && schema_matches_row(program, &node.row, node.schema())
        && (stage.output_class != QueryTableClass::Closed || closed_row(after))
        && signature_instance_in(Some(program), &program.node(argument).ty, &mapper.ty)
        && function.bound.is_none()
        && descriptor.body == body
        && checked_user_predicate(program, function, &mapper.ty))
    .then_some(child)
}

fn checked_symbolic_mapper<'a>(
    node: &'a Query,
    stage: EmptyQueryCallbackStage,
    program: &crate::hir::HirProgram,
    same_row: impl Fn(&Type, &Type) -> bool,
) -> Option<&'a Child> {
    use crate::hir::{executable::signature_instance_in, ExecutionIr, ExprKind, Target};

    let owner = program.arena.get(stage.origin.0)?;
    let (operation, callback, authored_input) = match stage.source {
        EmptyQueryCallbackSource::Direct => {
            let call = ExecutionIr::from_prepared(program).kernel_call(stage.origin)?;
            let [callback, _] = call.operands() else {
                return None;
            };
            (call.operation(), *callback, None)
        }
        EmptyQueryCallbackSource::Staged { prefix, reference } => {
            let ExprKind::Call(Target::Builtin(CoreOp::Apply), _) = &owner.kind else {
                return None;
            };
            let ExprKind::Call(Target::Builtin(CoreOp::Apply), operands) =
                &program.arena.get(prefix.0)?.kind
            else {
                return None;
            };
            let [_, callback] = operands.as_slice() else {
                return None;
            };
            let ExprKind::Reference(Target::Builtin(operation)) =
                program.arena.get(reference.0)?.kind
            else {
                return None;
            };
            (operation, *callback, None)
        }
        EmptyQueryCallbackSource::RetainedUnary {
            reference,
            input,
            callback: Some(callback),
            summary: None,
            summary_closure: None,
            ..
        } => {
            let ExprKind::Reference(Target::Builtin(operation)) =
                program.arena.get(reference.0)?.kind
            else {
                return None;
            };
            (
                operation,
                callback,
                Some(program.node(input).ty.query_row()?),
            )
        }
        EmptyQueryCallbackSource::Reshape { .. }
        | EmptyQueryCallbackSource::ClosedUnary { .. }
        | EmptyQueryCallbackSource::RetainedUnary { .. } => {
            return None;
        }
    };
    let (mapper, child) = match (&node.kind, operation) {
        (Plan::Project(mapper, child), CoreOp::QuerySelect)
            if schema_matches_row(program, &node.row, node.schema()) =>
        {
            (mapper, child)
        }
        (Plan::Filter(mapper, child), CoreOp::QueryFilter)
            if same_row(&node.row, &child.row) && Rc::ptr_eq(node.schema(), child.schema()) =>
        {
            (mapper, child)
        }
        _ => return None,
    };
    let Type::Fun(input, output) = &mapper.ty else {
        return None;
    };
    let output_matches = match operation {
        CoreOp::QuerySelect => {
            let class = match stage.input_class {
                QueryTableClass::Empty => QueryTableClass::Empty,
                _ => QueryTableClass::Closed,
            };
            same_row(output, &node.row)
                && stage.output_class == class
                && (class != QueryTableClass::Closed || closed_row(output))
        }
        CoreOp::QueryFilter => {
            **output == Type::Prim(Prim::B) && stage.input_class == stage.output_class
        }
        _ => false,
    };
    let fits = |declared, actual| signature_instance_in(Some(program), declared, actual);
    if owner.span != node.span
        || owner.lift_mode.is_some()
        || owner.callee_type.is_some()
        || !fits(owner.ty.query_row()?, &node.row)
        || !fits(&program.node(callback).ty, &mapper.ty)
        || !same_row(input, &child.row)
        || authored_input.is_some_and(|authored| !same_row(authored, &child.row))
        || !output_matches
    {
        return None;
    }
    matches_symbolic_mapper(program, stage.mapper?, &mapper.callback, &mapper.ty).then_some(child)
}

fn matches_symbolic_mapper(
    program: &crate::hir::HirProgram,
    mapper: crate::hir::executable::EmptyQueryMapper,
    callback: &V,
    signature: &Type,
) -> bool {
    use crate::hir::{
        executable::{signature_instance_in, EmptyQueryMapper},
        ExprKind, Target,
    };
    use crate::hir_eval::value::Function;

    let V::Fun(function) = callback else {
        return false;
    };
    if function.bound.is_some() {
        return false;
    }
    match (mapper, &function.code) {
        (EmptyQueryMapper::User(body), Function::User { descriptor, .. }) => {
            descriptor.body == body && checked_user_predicate(program, function, signature)
        }
        (EmptyQueryMapper::Projection(reference), Function::Projection(field, _)) => {
            program.arena.get(reference.0).is_some_and(|node| {
                matches!(&node.kind, ExprKind::Reference(Target::Projection(name)) if name == field)
                    && signature_instance_in(Some(program), &node.ty, signature)
            })
        }
        _ => false,
    }
}

fn admit_generic(
    mut node: &Query,
    program: &crate::hir::HirProgram,
    check: &mut CallbackProof<'_>,
) -> Option<NonZeroUsize> {
    let depth = usize::from(node.depth);
    if depth == 0 || depth > usize::from(resources::limits().max_depth) {
        return None;
    }
    let mut callbacks = [None; resources::DEPTH_CEILING as usize];
    let mut count = 0;
    let mut extent = 0;
    loop {
        let remaining = depth.checked_sub(extent)?;
        extent += 1;
        if remaining == 0
            || usize::from(node.depth) != remaining
            || !checked_plan_schema(program, &node.row, node.schema())
        {
            return None;
        }
        let mapper = checked_unary_in(node, |a, b| equivalent_value_template(program, a, b), true)?;
        let [Some(child), None] = node.kind.children() else {
            if remaining != 1 {
                return None;
            }
            break;
        };
        if let Some(mapper) = mapper {
            *callbacks.get_mut(count)? = Some((mapper, node.span));
            count += 1;
        }
        node = child;
    }
    // Preserve upstream-to-terminal admission, without preparing applications.
    callbacks[..count]
        .iter()
        .rev()
        .flatten()
        .all(|(mapper, span)| check(&mapper.callback, &mapper.ty, *span))
        .then(|| NonZeroUsize::new(extent))
        .flatten()
}

pub(super) fn checked_plan_schema(
    program: &crate::hir::HirProgram,
    row: &Type,
    schema: &TableSchema,
) -> bool {
    // Compare the entire row so that repeated symbolic fields agree.
    if row.find_map(Type::variable_id).is_none() {
        return schema_matches_row(program, row, schema);
    }
    let Some(expected) = program.instance_schema(&Type::Table(Box::new(row.clone()))) else {
        return false;
    };
    let schema_type = |schema: &TableSchema| match schema {
        TableSchema::Named(fields) => Type::Record(crate::types::Row {
            fields: fields.clone(),
            tail: None,
        }),
        TableSchema::Positional(items) => Type::Tuple(items.clone()),
    };
    equivalent_value_template(
        program,
        &schema_type(expected.as_ref()),
        &schema_type(schema),
    )
}

fn checked_unary(node: &Query) -> Option<Option<&Mapper>> {
    checked_unary_in(node, equivalent_type, false)
}

fn checked_unary_in(
    node: &Query,
    same: impl Fn(&Type, &Type) -> bool,
    symbolic: bool,
) -> Option<Option<&Mapper>> {
    let mapper = match &node.kind {
        Plan::Source(table) => {
            return Rc::ptr_eq(table.schema(), node.schema()).then_some(None);
        }
        Plan::Limit(_, child) | Plan::Distinct(child) => {
            if !same(&node.row, &child.row) || !Rc::ptr_eq(node.schema(), child.schema()) {
                return None;
            }
            None
        }
        Plan::Sort(mapper, _, child)
        | Plan::Project(mapper, child)
        | Plan::Filter(mapper, child)
        | Plan::Reshape(mapper, child)
        | Plan::Window(mapper, child) => {
            let Type::Fun(input, output) = &mapper.ty else {
                return None;
            };
            if !matches!(mapper.callback, V::Fun(_))
                || !symbolic && mapper.ty.find_map(Type::variable_id).is_some()
            {
                return None;
            }
            let valid = match &node.kind {
                Plan::Sort(..) => {
                    closed_row(output)
                        && same(input, &child.row)
                        && same(&node.row, &child.row)
                        && Rc::ptr_eq(node.schema(), child.schema())
                }
                Plan::Project(..) => same(input, &child.row) && same(output, &node.row),
                Plan::Filter(..) => {
                    same(input, &child.row)
                        && **output == Type::Prim(Prim::B)
                        && same(&node.row, &child.row)
                        && Rc::ptr_eq(node.schema(), child.schema())
                }
                Plan::Reshape(..) => {
                    matches!(input.as_ref(), Type::Table(before) if same(before, &child.row))
                        && matches!(output.as_ref(), Type::Table(after) if same(after, &node.row))
                }
                Plan::Window(..) => {
                    matches!(input.as_ref(), Type::Table(before) if same(before, &child.row))
                        && matches!((output.as_ref(), &node.row), (Type::Seq(cell), Type::Tuple(fields))
                            if matches!(fields.as_slice(), [before, after] if same(before, &child.row) && same(after, cell)))
                }
                _ => unreachable!("checked unary callback protocol"),
            };
            if !valid {
                return None;
            }
            Some(mapper)
        }
        Plan::Join { .. } | Plan::Aggregate(..) => return None,
    };
    Some(mapper)
}

mod graph;
pub(in crate::hir_eval) use graph::GraphAdmission;

/// A row's logical type relates fields by label; a table keeps its actual
/// ordered layout. Validate that relation without reordering either value.
fn schema_matches_row(program: &crate::hir::HirProgram, row: &Type, schema: &TableSchema) -> bool {
    schema_matches_row_in(program, row, schema, equivalent_type)
}

fn schema_matches_row_in(
    program: &crate::hir::HirProgram,
    row: &Type,
    schema: &TableSchema,
    same: impl Fn(&Type, &Type) -> bool,
) -> bool {
    let Some(expected) = program.instance_schema(&Type::Table(Box::new(row.clone()))) else {
        return false;
    };
    match (expected.as_ref(), schema) {
        (TableSchema::Named(expected), TableSchema::Named(actual)) => {
            expected.len() == actual.len()
                && expected.iter().all(|(name, ty)| {
                    actual
                        .iter()
                        .find(|(field, _)| field == name)
                        .is_some_and(|(_, actual)| same(ty, actual))
                })
        }
        (TableSchema::Positional(expected), TableSchema::Positional(actual)) => {
            expected.len() == actual.len() && expected.iter().zip(actual).all(|(a, b)| same(a, b))
        }
        _ => false,
    }
}

/// All supported plans are unary and replayable. Keep proof discovery bounded,
/// even when HIR or resource policy admits a deeper (reference-only) query.
fn admit(mut node: &Query, check: &mut CallbackProof<'_>, distinct: bool) -> Option<NonZeroUsize> {
    let depth = usize::from(node.depth);
    if depth > OWNED_BARRIERS {
        return None;
    }
    let mut barriers = [None; OWNED_BARRIERS];
    let mut count = 0;
    let mut need_distinct = distinct;
    let mut extent = 0;
    let extent = loop {
        // Re-derive the reservation bound from the exact immutable chain.
        // A malformed advertised depth must not hide unreserved work.
        let remaining = depth.checked_sub(extent)?;
        extent += 1;
        if remaining == 0
            || usize::from(node.depth) != remaining
            || node.row.find_map(Type::variable_id).is_some()
            || distinct && !matches!(node.schema.as_ref(), TableSchema::Named(_))
        {
            return None;
        }
        let (mapper, child) = match &node.kind {
            Plan::Source(source) => {
                if need_distinct || remaining != 1 || !Rc::ptr_eq(source.schema(), node.schema()) {
                    return None;
                }
                break NonZeroUsize::new(extent)?;
            }
            Plan::Limit(_, child)
                if child.row == node.row
                    && (!distinct || Rc::ptr_eq(child.schema(), node.schema())) =>
            {
                node = child;
                continue;
            }
            Plan::Distinct(child)
                if distinct
                    && child.row == node.row
                    && Rc::ptr_eq(child.schema(), node.schema()) =>
            {
                need_distinct = false;
                node = child;
                continue;
            }
            Plan::Reshape(mapper, child) | Plan::Window(mapper, child) if !distinct => {
                (mapper, child)
            }
            _ => return None,
        };
        let Type::Fun(input, output) = &mapper.ty else {
            return None;
        };
        if !matches!(mapper.callback, V::Fun(_))
            || mapper.ty.find_map(Type::variable_id).is_some()
            || !matches!(input.as_ref(), Type::Table(row) if **row == child.row)
        {
            return None;
        }
        match (&node.kind, output.as_ref(), &node.row) {
            (Plan::Reshape(..), Type::Table(result), row) if result.as_ref() == row => {}
            (Plan::Window(..), Type::Seq(cell), Type::Tuple(row)) if matches!(row.as_slice(), [before, after] if *before == child.row && after == cell.as_ref()) =>
                {}
            _ => return None,
        }
        *barriers.get_mut(count)? = Some((mapper, node.span));
        count += 1;
        node = child;
    };
    // A failed first callback admission cannot commit to a later one. The
    // scheduler uses this source-to-terminal order for exact body witnesses.
    barriers[..count]
        .iter()
        .rev()
        .flatten()
        .all(|(mapper, span)| check(&mapper.callback, &mapper.ty, *span))
        .then_some(extent)
}

enum Visit {
    Enter(Child),
    EnterGraph(Child, Rc<graph::SymbolicGraph>),
    Execute(Child, Option<SymbolicStage>),
    FilterProject {
        filter: Child,
        project: Child,
    },
    SymbolicFilterProject {
        filter: Child,
        project_input: QueryTableClass,
    },
}

#[allow(dead_code)]
enum OriginalVisitLayout {
    Enter(Child),
    Execute(Child),
    FilterProject { filter: Child, project: Child },
}
const _: () = assert!(std::mem::size_of::<Visit>() == std::mem::size_of::<OriginalVisitLayout>());

pub(in crate::hir_eval) struct Cursor {
    tasks: Vec<Visit>,
    values: Vec<V>,
    owned: bool,
    protocol: Protocol,
    _tasks: resources::MemoryReservation,
    _values: resources::MemoryReservation,
}

// Query pending storage participates in the historical NativeReturn charge.
// Replacing a bool with the protocol discriminant must not raise that anchor.
#[allow(dead_code)]
struct OriginalCursorLayout {
    tasks: Vec<Visit>,
    values: Vec<V>,
    owned: bool,
    distinct: bool,
    _tasks: resources::MemoryReservation,
    _values: resources::MemoryReservation,
}
const _: () = assert!(std::mem::size_of::<Cursor>() == std::mem::size_of::<OriginalCursorLayout>());

pub(in crate::hir_eval) enum Step {
    Done(V),
    Call(Demand, Pending),
    Rows(RowStage),
    Join(graph::JoinStage),
}

pub(in crate::hir_eval) enum RowOperation {
    Sort {
        descending: bool,
    },
    Filter,
    Project(Rc<TableSchema>),
    Aggregate {
        summarize: V,
        signature: Type,
        target: Rc<TableSchema>,
        curried_summary: bool,
    },
}

/// A row callback stage and its native result destination travel together.
pub(in crate::hir_eval) struct RowStage {
    owner: Child,
    input: V,
    cursor: Cursor,
    curried_summary: bool,
}

pub(in crate::hir_eval) struct RowResume {
    owner: Child,
    cursor: Cursor,
    schema: Rc<TableSchema>,
    parked_values: usize,
}

impl RowStage {
    pub(in crate::hir_eval) fn into_parts(self) -> (V, Type, V, RowOperation, Span, RowResume) {
        let (mapper, operation) = match &self.owner.kind {
            Plan::Sort(mapper, descending, _) => (
                mapper,
                RowOperation::Sort {
                    descending: *descending,
                },
            ),
            Plan::Filter(mapper, _) => (mapper, RowOperation::Filter),
            Plan::Project(mapper, _) => (mapper, RowOperation::Project(self.owner.schema.clone())),
            Plan::Aggregate(key, summarize, _) => (
                key,
                RowOperation::Aggregate {
                    summarize: summarize.callback.clone(),
                    signature: summarize.ty.clone(),
                    target: self.owner.schema.clone(),
                    curried_summary: self.curried_summary,
                },
            ),
            _ => unreachable!("checked query row stage owner"),
        };
        let (callback, signature, span) =
            (mapper.callback.clone(), mapper.ty.clone(), self.owner.span);
        let V::Table(table) = &self.input else {
            unreachable!("checked query row stage input table");
        };
        let schema = match &operation {
            RowOperation::Project(target) | RowOperation::Aggregate { target, .. } => {
                target.clone()
            }
            _ => table.schema().clone(),
        };
        (
            callback,
            signature,
            self.input,
            operation,
            span,
            RowResume {
                owner: self.owner,
                parked_values: self.cursor.values.len(),
                cursor: self.cursor,
                schema,
            },
        )
    }
}

impl RowResume {
    pub(in crate::hir_eval) fn curried_summary_bodies(
        &self,
        program: &crate::hir::HirProgram,
    ) -> Option<(crate::hir::ExprId, crate::hir::ExprId)> {
        let Plan::Aggregate(_, summary, _) = &self.owner.kind else {
            return None;
        };
        if !self.cursor.owned || !self.cursor.protocol.generic() {
            return None;
        }
        closed_suffix::curried_summary_bodies(program, summary)
    }

    fn validate_output(&self, output: &V) -> R<()> {
        let span = self.owner.span;
        let owns =
            |child: Option<&Child>| child.is_some_and(|child| Rc::ptr_eq(child, &self.owner));
        let matching_parent = match self.cursor.tasks.as_slice() {
            [] => true,
            [.., Visit::Execute(parent, _)] => {
                let [left, right] = parent.kind.children();
                owns(right.or(left))
            }
            [.., Visit::Execute(parent, _), Visit::Enter(right) | Visit::EnterGraph(right, _)] => {
                let [left, expected] = parent.kind.children();
                owns(left) && expected.is_some_and(|child| Rc::ptr_eq(child, right))
            }
            [.., Visit::FilterProject { project, .. }] => owns(project.kind.children()[0]),
            [.., Visit::SymbolicFilterProject { filter, .. }] => {
                owns(filter.kind.children()[0].and_then(|project| project.kind.children()[0]))
            }
            _ => false,
        };
        if !self.cursor.owned
            || !self.cursor.protocol.generic()
            || !matches!(
                self.owner.kind,
                Plan::Sort(..)
                    | Plan::Filter(..)
                    | Plan::Project(..)
                    | Plan::Aggregate(..)
                    | Plan::Join { .. }
            )
            || self.cursor.values.len() != self.parked_values
            || !matching_parent
            || !matches!(output, V::Table(table) if table.schema().as_ref() == self.schema.as_ref())
        {
            return Err(invariant(
                span,
                "query row stage returns to a foreign cursor or schema",
            ));
        }
        Ok(())
    }

    pub(in crate::hir_eval) fn accept(mut self, eval: &mut Eval<'_>, output: V) -> R<Step> {
        self.validate_output(&output)?;
        self.cursor.values.push(output);
        self.cursor.step(eval)
    }
}

#[must_use = "a query barrier must either consume its own return or be abandoned"]
pub(in crate::hir_eval) struct Pending {
    cursor: Cursor,
    returned: barriers::Returned,
}

#[allow(dead_code)]
pub(in crate::hir_eval) struct OriginalPendingQueryLayout {
    cursor: OriginalCursorLayout,
    returned: barriers::Returned,
}
const _: () =
    assert!(std::mem::size_of::<Pending>() == std::mem::size_of::<OriginalPendingQueryLayout>());

impl Pending {
    pub(in crate::hir_eval) fn symbolic_reshape_body(&self) -> Option<crate::hir::ExprId> {
        self.returned.symbolic_reshape_body()
    }

    /// This is the only way to move past a requested barrier. The VM must
    /// settle its ordinary checked callable lease before sending the value.
    pub(in crate::hir_eval) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<Step> {
        self.cursor.values.push(self.returned.accept(eval, value)?);
        self.cursor.step(eval)
    }
}

impl Cursor {
    fn enter(
        &mut self,
        eval: &mut Eval<'_>,
        node: Child,
        graph: Option<&Rc<graph::SymbolicGraph>>,
    ) -> R<()> {
        let enter_child = |child: &Child| match graph {
            Some(graph) => Visit::EnterGraph(child.clone(), graph.clone()),
            None => Visit::Enter(child.clone()),
        };
        if (!self.owned || self.protocol.generic()) && resources::optimized() {
            if let Plan::Filter(_, project) = &node.kind {
                if let Plan::Project(_, source) = &project.kind {
                    let visit = match graph.and_then(|graph| graph.stage(project)) {
                        Some(SymbolicStage::Rows(project_input)) => Visit::SymbolicFilterProject {
                            filter: node.clone(),
                            project_input,
                        },
                        _ => Visit::FilterProject {
                            filter: node.clone(),
                            project: project.clone(),
                        },
                    };
                    self.tasks.push(visit);
                    self.tasks.push(enter_child(source));
                    return Ok(());
                }
            }
        }
        match node.kind.children() {
            [Some(left), right] => {
                let execution = graph.and_then(|graph| graph.stage(&node));
                self.tasks.push(Visit::Execute(node.clone(), execution));
                if let Some(right) = right {
                    self.tasks.push(enter_child(right));
                }
                self.tasks.push(enter_child(left));
            }
            _ => {
                let Plan::Source(table) = &node.kind else {
                    unreachable!("query leaf")
                };
                eval.tick(node.span)?;
                self.values.push(V::Table(table.clone()));
            }
        }
        Ok(())
    }

    pub(in crate::hir_eval) fn step(mut self, eval: &mut Eval<'_>) -> R<Step> {
        while let Some(visit) = self.tasks.pop() {
            match visit {
                Visit::Enter(node) => self.enter(eval, node, None)?,
                Visit::EnterGraph(node, proof) => self.enter(eval, node, Some(&proof))?,
                Visit::FilterProject { filter, project } => {
                    self.filter_project(eval, filter, project, None)?;
                }
                Visit::SymbolicFilterProject {
                    filter,
                    project_input,
                } => {
                    let Plan::Filter(_, project) = &filter.kind else {
                        return Err(invariant(filter.span, "symbolic query lost its filter"));
                    };
                    self.filter_project(
                        eval,
                        filter.clone(),
                        project.clone(),
                        Some(project_input),
                    )?;
                }
                Visit::Execute(node, symbolic) => {
                    let right = node.kind.children()[1].map(|_| self.pop());
                    let left = self.pop();
                    if let Some(SymbolicStage::ClosedUnary { input, .. }) = symbolic {
                        let child = node.kind.children()[0].expect("checked closed query input");
                        if !matches!(&left, V::Table(table) if matching_barrier_input(eval, table, &child.row, input))
                        {
                            return Err(invariant(
                                node.span,
                                "closed query stage received a foreign input schema or extent",
                            ));
                        }
                    }
                    if self.owned
                        && self.protocol == Protocol::GenericGraph
                        && matches!(node.kind, Plan::Join { .. })
                    {
                        let input_classes = match symbolic {
                            Some(SymbolicStage::Join(classes)) => classes,
                            _ => [QueryTableClass::Closed; 2],
                        };
                        return graph::JoinStage::prepare(
                            node,
                            left,
                            right,
                            self,
                            eval,
                            input_classes,
                        )
                        .map(Step::Join);
                    }
                    if self.owned
                        && self.protocol.generic()
                        && matches!(
                            node.kind,
                            Plan::Sort(..)
                                | Plan::Filter(..)
                                | Plan::Project(..)
                                | Plan::Aggregate(..)
                        )
                    {
                        let child = node.kind.children()[0].expect("checked row stage input");
                        let V::Table(table) = &left else {
                            return Err(invariant(node.span, "query row stage lost its table"));
                        };
                        let matching_input = match symbolic {
                            Some(SymbolicStage::Rows(input)) => {
                                matching_symbolic_input(eval, table, &child.row, input)
                            }
                            Some(SymbolicStage::ClosedUnary { .. }) => true,
                            _ => checked_plan_schema(eval.p, &child.row, table.schema().as_ref()),
                        };
                        if !matching_input {
                            return Err(invariant(
                                node.span,
                                "query row stage received a foreign input schema",
                            ));
                        }
                        if let Plan::Filter(mapper, _) = &node.kind {
                            if let Some(value) =
                                column::filter(eval, &mapper.callback, table, node.span)
                            {
                                self.values.push(value?);
                                continue;
                            }
                        }
                        eval.tick(node.span)?;
                        if let Plan::Project(mapper, _) = &node.kind {
                            if let Some(value) = super::super::project(
                                eval,
                                &mapper.callback,
                                table,
                                node.schema(),
                                node.span,
                            ) {
                                self.values.push(value?);
                                continue;
                            }
                        }
                        return Ok(Step::Rows(RowStage {
                            owner: node,
                            input: left,
                            cursor: self,
                            curried_summary: matches!(
                                symbolic,
                                Some(SymbolicStage::ClosedUnary {
                                    curried_summary: true,
                                    ..
                                })
                            ),
                        }));
                    }
                    if matches!(node.kind, Plan::Reshape(..) | Plan::Window(..)) {
                        let (call, returned) = match symbolic {
                            Some(SymbolicStage::Reshape {
                                input,
                                output,
                                preserves_input,
                            }) => Demand::prepare_verified_reshape(
                                VerifiedReshape {
                                    owner: node,
                                    input,
                                    output,
                                    preserves_input,
                                },
                                left,
                                eval,
                            )?,
                            _ => Demand::prepare(
                                node,
                                left,
                                eval,
                                self.owned && self.protocol.generic(),
                            )?,
                        };
                        return Ok(Step::Call(
                            call,
                            Pending {
                                cursor: self,
                                returned,
                            },
                        ));
                    }
                    if self.owned
                        && !(matches!(node.kind, Plan::Limit(..))
                            || (self.protocol == Protocol::Distinct || self.protocol.generic())
                                && matches!(node.kind, Plan::Distinct(..)))
                    {
                        return Err(invariant(
                            node.span,
                            "owned query reached an unadmitted stage",
                        ));
                    }
                    self.values.push(node.evaluate_stage(eval, left, right)?);
                }
            }
        }
        Ok(Step::Done(self.pop()))
    }

    fn filter_project(
        &mut self,
        eval: &mut Eval<'_>,
        filter: Child,
        project: Child,
        symbolic: Option<QueryTableClass>,
    ) -> R<()> {
        let value = self.pop();
        let (Plan::Project(mapper, child), Plan::Filter(predicate, _)) =
            (&project.kind, &filter.kind)
        else {
            return Err(invariant(
                filter.span,
                "query lost its filter and projection pair",
            ));
        };
        if let V::Table(table) = &value {
            if symbolic
                .is_some_and(|input| !matching_symbolic_input(eval, table, &child.row, input))
            {
                return Err(invariant(
                    project.span,
                    "symbolic projection received a foreign input",
                ));
            }
            if let Some(fast) = column::push_filter(
                eval,
                table,
                &mapper.callback,
                project.schema(),
                &predicate.callback,
                filter.span,
            ) {
                self.values.push(fast?);
                return Ok(());
            }
        }
        if self.owned {
            // Resume ordinary stages without repeating the child.
            let filter_input = symbolic.map(|class| {
                SymbolicStage::Rows(if class == QueryTableClass::Empty {
                    QueryTableClass::Empty
                } else {
                    QueryTableClass::Closed
                })
            });
            self.values.push(value);
            self.tasks.push(Visit::Execute(filter, filter_input));
            self.tasks
                .push(Visit::Execute(project, symbolic.map(SymbolicStage::Rows)));
        } else {
            let projected = project.evaluate_stage(eval, value, None)?;
            self.values
                .push(filter.evaluate_stage(eval, projected, None)?);
        }
        Ok(())
    }

    fn pop(&mut self) -> V {
        self.values.pop().expect("checked query stack balance")
    }
}

fn matching_barrier_input(
    eval: &Eval<'_>,
    table: &Table,
    row: &Type,
    class: QueryTableClass,
) -> bool {
    matching_symbolic_input(eval, table, row, class)
        && (class != QueryTableClass::AbsentOptionals
            || table.len() == 0
            || closed_row(row)
            || table.matches_absent_optionals(row))
}

fn matching_symbolic_input(
    eval: &Eval<'_>,
    table: &Table,
    row: &Type,
    class: QueryTableClass,
) -> bool {
    if class == QueryTableClass::Empty {
        table.matches_empty_schema(eval.p, row)
    } else {
        table.matches_schema_instance(eval.p, row)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod capacity_tests {
    use super::*;
    use crate::{hir_eval::RuntimeOptions, types::Prim};

    fn unary_limits(depth: usize) -> Rc<Query> {
        let fields = vec![Type::Prim(Prim::Z), Type::Prim(Prim::Z)];
        let row = Type::Tuple(fields.clone());
        let schema = Rc::new(TableSchema::Positional(fields));
        let V::Table(table) = Table::from_rows(SharedValues::from([]), schema.clone()) else {
            unreachable!()
        };
        let mut next = Plan::Source(table);
        for at in 0..depth {
            let V::Query(query) = Query::make(&row, schema.clone(), next, Span::new(at, at + 1))
                .ok()
                .unwrap()
            else {
                unreachable!()
            };
            if at + 1 == depth {
                return query;
            }
            next = Plan::Limit(exact_i128(0, Domain::Natural), query);
        }
        unreachable!()
    }

    #[test]
    fn query_owned_cursor_charges_and_releases_only_proved_unary_capacity() {
        let scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
        let mut unexpected_callback = |_: &V, _: &Type, _: Span| panic!("not a callback stage");
        for depth in [1, 5, OWNED_BARRIERS] {
            let query = unary_limits(depth);
            let baseline = scope.tracked_live_bytes();
            let span = query.span;

            let owned = Ticket::prepare(&query, Some(&mut unexpected_callback))
                .unwrap()
                .open_compact_owned(span)
                .ok()
                .unwrap();
            assert_eq!(
                scope.tracked_live_bytes() - baseline,
                depth * std::mem::size_of::<Visit>() + std::mem::size_of::<V>()
            );
            assert_eq!(owned.tasks.len(), 1);
            assert!(owned.tasks.capacity() >= depth);
            assert!(owned.values.capacity() >= 1);
            drop(owned);
            assert_eq!(scope.tracked_live_bytes(), baseline);

            let legacy_bytes =
                2 * depth * std::mem::size_of::<Visit>() + depth * std::mem::size_of::<V>();
            let preview = Ticket::prepare(&query, Some(&mut unexpected_callback))
                .unwrap()
                .open(span)
                .ok()
                .unwrap();
            assert!(preview.owned);
            assert_eq!(scope.tracked_live_bytes() - baseline, legacy_bytes);
            drop(preview);
            assert_eq!(scope.tracked_live_bytes(), baseline);

            let reference = Ticket::prepare(&query, None)
                .unwrap()
                .open(span)
                .ok()
                .unwrap();
            assert!(!reference.owned);
            assert_eq!(scope.tracked_live_bytes() - baseline, legacy_bytes);
            drop(reference);
            assert_eq!(scope.tracked_live_bytes(), baseline);
            assert!(Ticket::prepare(&query, None)
                .unwrap()
                .open_compact_owned(span)
                .is_err());
        }
    }

    #[test]
    fn query_owned_cursor_cannot_reserve_using_forged_depth() {
        let _scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
        let mut unexpected_callback = |_: &V, _: &Type, _: Span| panic!("not a callback stage");

        for forged in [0, 1, 4, OWNED_BARRIERS as u16 + 1] {
            let mut query = unary_limits(3);
            Rc::get_mut(&mut query).unwrap().depth = forged;
            assert!(Ticket::prepare(&query, Some(&mut unexpected_callback)).is_none());
        }

        // A correct root depth is insufficient when an intermediate claim
        // fails to describe its own remaining chain.
        let mut query = unary_limits(3);
        let Plan::Limit(_, child) = &mut Rc::get_mut(&mut query).unwrap().kind else {
            unreachable!()
        };
        Rc::get_mut(child).unwrap().depth = 1;
        assert!(Ticket::prepare(&query, Some(&mut unexpected_callback)).is_none());
    }
}
