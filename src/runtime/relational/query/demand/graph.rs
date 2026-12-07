//! Checked binary query demand. Admission memoizes identity, while execution
//! visits each occurrence in the original left-to-right order.
use super::*;
use crate::{
    hir::{
        executable::{
            signature_instance_in, EmptyQueryJoin, EmptyQueryMapper, ExecutableModule,
            OrdinaryQueryCall, OrdinaryQueryPlan, QueryJoinInput, QueryJoinSite,
        },
        ExecutionIr, ExprId, HirProgram,
    },
    hir_eval::{
        joins::JoinCursor,
        resources::{TrackedMap, TrackedVec},
    },
};

pub(in crate::hir_eval) enum GraphAdmission {
    Owned(Ticket),
    Invalid,
}

#[derive(Clone, Copy)]
struct Capacity {
    tasks: NonZeroUsize,
    values: NonZeroUsize,
}

enum Walk<'a> {
    Enter(&'a Query),
    Leave(&'a Query, [Option<&'a Mapper>; 2]),
}

type CertifiedStages = TrackedMap<*const Query, Option<SymbolicStage>>;

fn mark_stage(
    stages: &mut CertifiedStages,
    node: &Child,
    stage: Option<SymbolicStage>,
    span: Span,
) -> R<bool> {
    let address = Rc::as_ptr(node);
    if let Some(previous) = stages.get(&address) {
        return Ok(*previous == stage);
    }
    stages
        .try_insert(address, stage)
        .map_err(|why| error(span, why))?;
    Ok(true)
}

/// The graph is immutable once admitted. Only these symbolic nodes need
/// special execution tags. The cursor still schedules every edge occurrence.
pub(super) struct SymbolicGraph {
    stages: CertifiedStages,
    _memory: resources::MemoryReservation,
}

impl SymbolicGraph {
    pub(super) fn stage(&self, node: &Child) -> Option<SymbolicStage> {
        self.stages.get(&Rc::as_ptr(node)).copied().flatten()
    }
}

pub(super) fn prepare_symbolic(
    input: &Child,
    row: &Type,
    proof: EmptyQueryPlan,
    program: &HirProgram,
    image: &ExecutableModule,
    check: Option<&mut CallbackProof<'_>>,
) -> R<Option<SymbolicTicket>> {
    let Some(stages) = verify_frontiers(input, row, proof, program, image)? else {
        return Ok(None);
    };
    let admission = match check {
        Some(check) => Ticket::prepare_graph_with(input, row, program, check, Some(&stages))?,
        // A return transports the already checked callable identities. Only
        // demand opens the ordinary VM callable/evidence lease.
        None => {
            Ticket::prepare_graph_with(input, row, program, &mut |_, _, _| true, Some(&stages))?
        }
    };
    let GraphAdmission::Owned(ticket) = admission else {
        return Ok(None);
    };
    let memory =
        resources::reserve_for::<SymbolicGraph>(1).map_err(|why| error(input.span, why))?;
    Ok(Some(SymbolicTicket {
        ticket,
        entries: SymbolicEntries::Graph(Rc::new(SymbolicGraph {
            stages,
            _memory: memory,
        })),
    }))
}

fn verify_frontiers(
    input: &Child,
    row: &Type,
    proof: EmptyQueryPlan,
    program: &HirProgram,
    image: &ExecutableModule,
) -> R<Option<CertifiedStages>> {
    let mut stages = CertifiedStages::default();
    let mut ordinary = TrackedMap::<*const Query, OrdinaryQueryPlan>::default();
    let mut roots = TrackedMap::<*const Query, EmptyQueryPlan>::default();
    let mut joins = TrackedMap::<*const Query, EmptyQueryJoin>::default();
    let mut walk = TrackedVec::new();
    let alloc = |why| error(input.span, why);
    walk.try_push((input, row, QueryJoinInput::Signed(proof)))
        .map_err(alloc)?;
    while let Some((node, row, proof)) = walk.pop() {
        if !signature_instance_in(Some(program), row, &node.row)
            || !signature_instance_in(Some(program), &node.row, row)
        {
            return Ok(None);
        }
        let proof = match proof {
            QueryJoinInput::Ordinary(proof) => {
                let address = Rc::as_ptr(node);
                if let Some(previous) = ordinary.get(&address) {
                    if *previous != proof {
                        return Ok(None);
                    }
                    continue;
                }
                let Some(inputs) = checked_ordinary_inputs(node, proof, program, image) else {
                    return Ok(None);
                };
                ordinary.try_insert(address, proof).map_err(alloc)?;
                for input in inputs.into_iter().rev().flatten() {
                    walk.try_push(input).map_err(alloc)?;
                }
                continue;
            }
            QueryJoinInput::Signed(proof) => proof,
        };
        if let Some(previous) = roots.get(&Rc::as_ptr(node)) {
            if *previous != proof {
                return Ok(None);
            }
            continue;
        }
        roots.try_insert(Rc::as_ptr(node), proof).map_err(alloc)?;
        let (anchor, join) = match proof.anchor {
            QueryPlanAnchor::Table(kind) | QueryPlanAnchor::MaterializedTable(kind) => {
                ((1, kind.into()), None)
            }
            QueryPlanAnchor::Join => {
                let Some(proof) = image.empty_query_join(proof.source) else {
                    return Ok(None);
                };
                ((proof.depth, proof.output_class), Some(proof))
            }
        };
        let Some((base, execution)) =
            checked_symbolic_spine(node, row, proof, anchor, program, &|id| {
                image.empty_query_callback(id)
            })
        else {
            return Ok(None);
        };
        let mut cursor = node;
        while !Rc::ptr_eq(cursor, base) {
            let stage = Some(execution[usize::from(cursor.depth) - 1]);
            if !mark_stage(&mut stages, cursor, stage, input.span)? {
                return Ok(None);
            }
            cursor = cursor.kind.children()[0].expect("checked symbolic spine");
        }
        let execution =
            join.map(|join| SymbolicStage::Join(join.inputs.map(QueryJoinInput::table_class)));
        if !mark_stage(&mut stages, base, execution, input.span)? {
            return Ok(None);
        }
        if let Some(join) = join {
            if let Some(previous) = joins.get(&Rc::as_ptr(base)) {
                if *previous != join {
                    return Ok(None);
                }
                continue;
            }
            joins.try_insert(Rc::as_ptr(base), join).map_err(alloc)?;
            let Some(inputs) = checked_signed_join(base, join, program) else {
                return Ok(None);
            };
            for (child, row, proof) in inputs.into_iter().rev() {
                walk.try_push((child, row, proof)).map_err(alloc)?;
            }
        } else {
            let Some((authored_row, span)) = authored_symbolic_source(program, proof.source) else {
                return Ok(None);
            };
            if !checked_symbolic_source(base, authored_row, span, proof.anchor, program) {
                return Ok(None);
            }
        }
    }
    Ok(Some(stages))
}

type InputWitness<'a> = (&'a Child, &'a Type, QueryJoinInput);

fn checked_ordinary_inputs<'a>(
    node: &'a Query,
    proof: OrdinaryQueryPlan,
    program: &'a HirProgram,
    image: &ExecutableModule,
) -> Option<[Option<InputWitness<'a>>; 2]> {
    use CoreOp::*;

    let link = image
        .ordinary_query_link(proof.origin)
        .filter(|link| link.plan == proof)?;
    let call = OrdinaryQueryCall::check(ExecutionIr::from_prepared(program), proof.origin)?;
    let authored = program.node(proof.origin);
    if authored.span != node.span
        || usize::from(node.depth) != proof.depth
        || !closed_row(&node.row)
        || !equivalent_type(authored.ty.query_row()?, &node.row)
        || !schema_matches_row(program, &node.row, node.schema())
    {
        return None;
    }
    let mappers = match (&node.kind, call.operation) {
        (Plan::Source(_), QueryFrom)
        | (Plan::Project(..), QuerySelect)
        | (Plan::Filter(..), QueryFilter)
        | (Plan::Limit(..), QueryLimit)
        | (Plan::Distinct(..), QueryDistinct)
        | (Plan::Sort(..), QuerySort)
        | (Plan::Sort(_, false, _), QuerySortAsc)
        | (Plan::Sort(_, true, _), QuerySortDesc)
        | (Plan::Window(..), QueryWindow)
        | (Plan::Reshape(..), QueryReshape) => [checked_unary(node)?, None],
        (Plan::Aggregate(key, summary, _), QueryAggregate) if checked_aggregate(node) => {
            [Some(key), Some(summary)]
        }
        (
            Plan::Join {
                op,
                left_key,
                right_key,
                ..
            },
            operation,
        ) if eager_join(operation) == Some(*op) && checked_join(node) => {
            [Some(left_key), Some(right_key)]
        }
        _ => return None,
    };
    for (index, actual) in mappers.into_iter().enumerate() {
        match (actual, call.callbacks[index], link.mappers[index]) {
            (None, None, None) => {}
            (Some(actual), Some(authored), Some(mapper))
                if checked_graph_mapper(
                    program,
                    actual,
                    authored,
                    mapper,
                    call.operation == QueryAggregate && index == 1,
                ) => {}
            _ => return None,
        }
    }
    let mut inputs = [None; 2];
    for (index, child) in node.kind.children().into_iter().enumerate() {
        match (child, call.inputs[index], link.inputs[index]) {
            (None, None, None) => {}
            (Some(child), Some(authored), Some(proof)) => {
                let row = program.node(authored).ty.query_row()?;
                inputs[index] = Some((child, row, QueryJoinInput::Ordinary(proof)));
            }
            _ => return None,
        }
    }
    Some(inputs)
}

fn checked_graph_mapper(
    program: &HirProgram,
    actual: &Mapper,
    authored: ExprId,
    proof: EmptyQueryMapper,
    group_summary: bool,
) -> bool {
    use crate::hir_eval::value::Function;

    if !closed_row(&actual.ty) || !equivalent_type(&program.node(authored).ty, &actual.ty) {
        return false;
    }
    if group_summary {
        let (V::Fun(fun), EmptyQueryMapper::User(body)) = (&actual.callback, proof) else {
            return false;
        };
        fun.bound.is_none()
            && matches!(&fun.code, Function::User { descriptor, .. } if descriptor.body == body)
            && checked_user_callback(program, fun, &actual.ty, 1..=2)
    } else {
        matches_symbolic_mapper(program, proof, &actual.callback, &actual.ty)
    }
}

fn eager_join(operation: CoreOp) -> Option<CoreOp> {
    Some(match operation {
        CoreOp::QueryJoin => CoreOp::InnerJoin,
        CoreOp::QueryLeft => CoreOp::LeftJoin,
        CoreOp::QuerySemi => CoreOp::SemiJoin,
        CoreOp::QueryAnti => CoreOp::AntiJoin,
        _ => return None,
    })
}

fn checked_signed_join<'a>(
    node: &'a Query,
    proof: EmptyQueryJoin,
    program: &'a HirProgram,
) -> Option<[InputWitness<'a>; 2]> {
    let site = QueryJoinSite::check(ExecutionIr::from_prepared(program), proof.origin)?;
    let authored = program.node(proof.origin);
    let Plan::Join {
        op,
        left_key,
        right_key,
        left,
        right,
    } = &node.kind
    else {
        return None;
    };
    let same = |left: &Type, right: &Type| {
        signature_instance_in(Some(program), left, right)
            && signature_instance_in(Some(program), right, left)
    };
    let classes = proof.inputs.map(QueryJoinInput::table_class);
    if eager_join(proof.operation)? != *op
        || site.operation != proof.operation
        || authored.span != node.span
        || usize::from(node.depth) != proof.depth
        || proof.output_class == QueryTableClass::Closed && !closed_row(&node.row)
        || classes[0] == QueryTableClass::Closed && !closed_row(&left.row)
        || classes[1] == QueryTableClass::Closed && !closed_row(&right.row)
        || !same(authored.ty.query_row()?, &node.row)
        || !schema_matches_row_in(program, &node.row, node.schema(), same)
        || !checked_join_in(node, same, true)
        || !proof
            .inputs
            .iter()
            .any(|input| matches!(input, QueryJoinInput::Signed(_)))
    {
        return None;
    }
    let child_row = |index: usize| program.node(site.inputs[index]).ty.query_row();
    let checked_key = |index: usize, mapper: &Mapper| {
        same(&program.node(site.callbacks[index]).ty, &mapper.ty)
            && matches_symbolic_mapper(program, proof.mappers[index], &mapper.callback, &mapper.ty)
    };
    if !checked_key(0, left_key) || !checked_key(1, right_key) {
        return None;
    }
    let [left_proof, right_proof] = proof.inputs;
    Some([
        (left, child_row(0)?, left_proof),
        (right, child_row(1)?, right_proof),
    ])
}

fn checked_join(node: &Query) -> bool {
    checked_join_in(node, equivalent_type, false)
}

fn checked_join_in(node: &Query, same: impl Fn(&Type, &Type) -> bool, symbolic: bool) -> bool {
    let Plan::Join {
        op,
        left_key,
        right_key,
        left,
        right,
    } = &node.kind
    else {
        return false;
    };
    let fits = |mapper: &Mapper, row: &Type| {
        matches!(&mapper.ty, Type::Fun(input, key) if same(input, row) && closed_row(key))
            && matches!(mapper.callback, V::Fun(_))
            && (symbolic || mapper.ty.find_map(Type::variable_id).is_none())
    };
    if !fits(left_key, &left.row) || !fits(right_key, &right.row) {
        return false;
    }
    let (Type::Fun(_, lk), Type::Fun(_, rk)) = (&left_key.ty, &right_key.ty) else {
        return false;
    };
    if !same(lk, rk) {
        return false;
    }
    match op {
        CoreOp::InnerJoin | CoreOp::LeftJoin => {
            let Type::Tuple(fields) = &node.row else {
                return false;
            };
            let [a, b] = fields.as_slice() else {
                return false;
            };
            same(a, &left.row)
                && if *op == CoreOp::LeftJoin {
                    matches!(b, Type::Optional(row) if same(row, &right.row))
                } else {
                    same(b, &right.row)
                }
        }
        CoreOp::SemiJoin | CoreOp::AntiJoin => {
            same(&node.row, &left.row) && Rc::ptr_eq(node.schema(), left.schema())
        }
        _ => false,
    }
}

pub(super) fn checked_aggregate(node: &Query) -> bool {
    checked_aggregate_in(node, equivalent_type, false)
}

pub(super) fn checked_aggregate_in(
    node: &Query,
    same: impl Fn(&Type, &Type) -> bool,
    symbolic: bool,
) -> bool {
    let Plan::Aggregate(key, summarize, child) = &node.kind else {
        return false;
    };
    let (Type::Fun(row, key_type), Type::Fun(summary_key, residual)) = (&key.ty, &summarize.ty)
    else {
        return false;
    };
    let Type::Fun(table, output) = residual.as_ref() else {
        return false;
    };
    matches!(key.callback, V::Fun(_))
        && matches!(summarize.callback, V::Fun(_))
        && closed_row(key_type)
        && closed_row(output)
        && (symbolic || closed_row(&key.ty) && closed_row(&summarize.ty))
        && same(row, &child.row)
        && same(key_type, summary_key)
        && matches!(table.as_ref(), Type::Table(input) if same(input, &child.row))
        && same(output, &node.row)
}

impl Ticket {
    pub(in crate::hir_eval) fn prepare_graph(
        input: &Rc<Query>,
        row: &Type,
        program: &crate::hir::HirProgram,
        check: &mut CallbackProof<'_>,
    ) -> R<GraphAdmission> {
        Self::prepare_graph_with(input, row, program, check, None)
    }

    fn prepare_graph_with(
        input: &Rc<Query>,
        row: &Type,
        program: &crate::hir::HirProgram,
        check: &mut CallbackProof<'_>,
        symbolic: Option<&CertifiedStages>,
    ) -> R<GraphAdmission> {
        use GraphAdmission::{Invalid, Owned};
        if symbolic.is_none() && !equivalent_value_template(program, &input.row, row)
            || input.depth > resources::limits().max_depth
        {
            return Ok(Invalid);
        }
        // An authored plan can share both children at every Join. Visit each
        // identity once at preflight so that sharing cannot amplify this work.
        let mut memo = TrackedMap::<*const Query, Capacity>::default();
        let mut callbacks: TrackedVec<(&Mapper, Span)> = TrackedVec::new();
        let mut walk = TrackedVec::new();
        let alloc = |why| error(input.span, why);
        walk.try_push(Walk::Enter(input)).map_err(alloc)?;
        while let Some(visit) = walk.pop() {
            match visit {
                Walk::Enter(node) => {
                    if memo.get(&(node as *const Query)).is_some() {
                        continue;
                    }
                    let [left, right] = node.kind.children();
                    let depth = 1 + usize::from(
                        left.map_or(0, |v| v.depth)
                            .max(right.map_or(0, |v| v.depth)),
                    );
                    let signed = symbolic
                        .is_some_and(|stages| stages.get(&(node as *const Query)).is_some());
                    if usize::from(node.depth) != depth
                        || !signed && !checked_plan_schema(program, &node.row, node.schema())
                    {
                        return Ok(Invalid);
                    }
                    // Signed callbacks were already checked against their exact
                    // authored origins and live lexical callable descriptors.
                    let same = |a: &Type, b: &Type| equivalent_value_template(program, a, b);
                    let mappers = match &node.kind {
                        _ if signed => [None, None],
                        Plan::Aggregate(key, summarize, _) => {
                            if !checked_aggregate_in(node, same, true) {
                                return Ok(Invalid);
                            }
                            [Some(key), Some(summarize)]
                        }
                        Plan::Join {
                            left_key,
                            right_key,
                            ..
                        } => {
                            if !checked_join_in(node, same, true) {
                                return Ok(Invalid);
                            }
                            [Some(left_key), Some(right_key)]
                        }
                        _ => {
                            let Some(mapper) = checked_unary_in(node, same, true) else {
                                return Ok(Invalid);
                            };
                            [mapper, None]
                        }
                    };
                    walk.try_push(Walk::Leave(node, mappers)).map_err(alloc)?;
                    if let Some(right) = right {
                        walk.try_push(Walk::Enter(right)).map_err(alloc)?;
                    }
                    if let Some(left) = left {
                        walk.try_push(Walk::Enter(left)).map_err(alloc)?;
                    }
                }
                Walk::Leave(node, mappers) => {
                    let child_capacity = |child: &Child| memo.get(&Rc::as_ptr(child)).copied();
                    let [left, right] = node
                        .kind
                        .children()
                        .map(|child| child.and_then(child_capacity));
                    let (tasks, values) = match (left, right) {
                        (Some(left), Some(right)) => (
                            (left.tasks.get() + 2).max(right.tasks.get() + 1),
                            left.values.get().max(right.values.get() + 1),
                        ),
                        (Some(left), None) => (left.tasks.get() + 1, left.values.get()),
                        (None, None) => (1, 1),
                        (None, Some(_)) => return Ok(Invalid),
                    };
                    memo.try_insert(
                        node as *const Query,
                        Capacity {
                            tasks: NonZeroUsize::new(tasks).expect("positive query task capacity"),
                            values: NonZeroUsize::new(values)
                                .expect("positive query value capacity"),
                        },
                    )
                    .map_err(alloc)?;
                    for mapper in mappers.into_iter().flatten() {
                        callbacks.try_push((mapper, node.span)).map_err(alloc)?;
                    }
                }
            }
        }
        if !callbacks
            .iter()
            .all(|(mapper, span)| check(&mapper.callback, &mapper.ty, *span))
        {
            return Ok(Invalid);
        }
        let capacity = memo.get(&Rc::as_ptr(input)).expect("checked root");
        Ok(Owned(Self {
            input: input.clone(),
            owned_extent: Some(capacity.tasks),
            owned_values: capacity.values,
            protocol: Protocol::GenericGraph,
        }))
    }
}

pub(in crate::hir_eval) struct JoinStage {
    join: JoinCursor,
    resume: RowResume,
    span: Span,
}

impl JoinStage {
    pub(super) fn prepare(
        owner: Child,
        left_input: V,
        right_input: Option<V>,
        cursor: Cursor,
        eval: &mut Eval<'_>,
        classes: [QueryTableClass; 2],
    ) -> R<Self> {
        let span = owner.span;
        let Plan::Join {
            op,
            left_key,
            right_key,
            left,
            right,
        } = &owner.kind
        else {
            return Err(invariant(span, "query join lost its checked plan"));
        };
        let Some(right_input) = right_input else {
            return Err(invariant(span, "query join lost its right table"));
        };
        for ((value, child), class) in [(&left_input, left), (&right_input, right)]
            .into_iter()
            .zip(classes)
        {
            let V::Table(table) = value else {
                return Err(invariant(span, "query join lost its input table"));
            };
            let fits = if class == QueryTableClass::Closed || closed_row(&child.row) {
                checked_plan_schema(eval.p, &child.row, table.schema().as_ref())
                    && (class != QueryTableClass::Empty || table.len() == 0)
            } else {
                matching_barrier_input(eval, table, &child.row, class)
            };
            if !fits {
                return Err(invariant(
                    span,
                    "query join received a foreign input schema or extent",
                ));
            }
        }
        let schema = match (&left_input, op) {
            (V::Table(table), CoreOp::SemiJoin | CoreOp::AntiJoin) => table.schema().clone(),
            _ => owner.schema.clone(),
        };
        eval.tick(span)?;
        let join = JoinCursor::open_after_tick(
            *op,
            vec![
                left_key.callback.clone(),
                right_key.callback.clone(),
                left_input,
                right_input,
            ],
            &[
                left_key.ty.clone(),
                right_key.ty.clone(),
                Type::Table(Box::new(left.row.clone())),
                Type::Table(Box::new(right.row.clone())),
            ],
            (&Type::Table(Box::new(owner.row.clone())), Some(&schema)),
            eval,
            span,
            false,
        )?;
        Ok(Self {
            join,
            resume: RowResume {
                owner,
                parked_values: cursor.values.len(),
                cursor,
                schema,
            },
            span,
        })
    }

    pub(in crate::hir_eval) fn into_parts(self) -> (JoinCursor, RowResume, Span) {
        (self.join, self.resume, self.span)
    }
}
