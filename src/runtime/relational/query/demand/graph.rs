//! Checked binary query demand. Admission memoizes identity, while execution
//! visits each occurrence in the original left-to-right order.
use super::*;
use crate::{
    hir::{
        executable::{
            closed_query_source, signature_instance_in, EmptyQueryJoin, ExecutableModule,
            QueryJoinInput, QueryJoinSite,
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
) -> R<Option<SymbolicTicket>> {
    let Some(stages) = verify_frontiers(input, row, proof, program, image)? else {
        return Ok(None);
    };
    let GraphAdmission::Owned(ticket) =
        Ticket::prepare_graph_with(input, row, program, &mut |_, _, _| false, Some(&stages))?
    else {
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
            QueryJoinInput::OrdinarySource(origin) => {
                if !ordinary_source(node, origin, program) {
                    return Ok(None);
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
            QueryPlanAnchor::Table(kind) => ((1, kind.into()), None),
            QueryPlanAnchor::Join => {
                let Some(proof) = image.empty_query_join(proof.source) else {
                    return Ok(None);
                };
                ((proof.depth, QueryTableClass::Closed), Some(proof))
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
        if !mark_stage(&mut stages, base, None, input.span)? {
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
            let QueryPlanAnchor::Table(kind) = proof.anchor else {
                unreachable!("source anchor has table kind");
            };
            let Some((authored_row, span)) = authored_symbolic_source(program, proof.source) else {
                return Ok(None);
            };
            if !checked_symbolic_source(base, authored_row, span, kind, program) {
                return Ok(None);
            }
        }
    }
    Ok(Some(stages))
}

fn ordinary_source(node: &Query, origin: ExprId, program: &HirProgram) -> bool {
    let Some(authored) = program.arena.get(origin.0) else {
        return false;
    };
    closed_query_source(ExecutionIr::from_prepared(program), origin)
        && authored.span == node.span
        && authored
            .ty
            .query_row()
            .is_some_and(|row| equivalent_type(row, &node.row))
        && matches!(&node.kind, Plan::Source(_))
}

fn checked_signed_join<'a>(
    node: &'a Query,
    proof: EmptyQueryJoin,
    program: &'a HirProgram,
) -> Option<[(&'a Child, &'a Type, QueryJoinInput); 2]> {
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
    let eager = match proof.operation {
        CoreOp::QueryJoin => CoreOp::InnerJoin,
        CoreOp::QueryLeft => CoreOp::LeftJoin,
        CoreOp::QuerySemi => CoreOp::SemiJoin,
        CoreOp::QueryAnti => CoreOp::AntiJoin,
        _ => return None,
    };
    if eager != *op
        || site.operation != proof.operation
        || authored.span != node.span
        || usize::from(node.depth) != proof.depth
        || !closed_row(&node.row)
        || !closed_row(&left.row)
        || !closed_row(&right.row)
        || !equivalent_type(authored.ty.query_row()?, &node.row)
        || !schema_matches_row(program, &node.row, node.schema())
        || !checked_join(node)
        || !proof
            .inputs
            .iter()
            .any(|input| matches!(input, QueryJoinInput::Signed(_)))
    {
        return None;
    }
    let authorized = |index: usize, mapper: &Mapper| {
        let ty = &program.node(site.callbacks[index]).ty;
        closed_row(&mapper.ty)
            && equivalent_type(ty, &mapper.ty)
            && matches_symbolic_mapper(program, proof.mappers[index], &mapper.callback, &mapper.ty)
    };
    let child_row = |index: usize| program.node(site.inputs[index]).ty.query_row();
    if !authorized(0, left_key) || !authorized(1, right_key) {
        return None;
    }
    let [left_proof, right_proof] = proof.inputs;
    Some([
        (left, child_row(0)?, left_proof),
        (right, child_row(1)?, right_proof),
    ])
}

fn checked_join(node: &Query) -> bool {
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
        matches!(&mapper.ty, Type::Fun(input, _) if equivalent_type(input, row))
            && matches!(mapper.callback, V::Fun(_))
            && mapper.ty.find_map(Type::variable_id).is_none()
    };
    if !fits(left_key, &left.row) || !fits(right_key, &right.row) {
        return false;
    }
    let (Type::Fun(_, lk), Type::Fun(_, rk)) = (&left_key.ty, &right_key.ty) else {
        return false;
    };
    if !equivalent_type(lk, rk) {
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
            equivalent_type(a, &left.row)
                && if *op == CoreOp::LeftJoin {
                    matches!(b, Type::Optional(row) if equivalent_type(row, &right.row))
                } else {
                    equivalent_type(b, &right.row)
                }
        }
        CoreOp::SemiJoin | CoreOp::AntiJoin => {
            equivalent_type(&node.row, &left.row) && Rc::ptr_eq(node.schema(), left.schema())
        }
        _ => false,
    }
}

pub(super) fn checked_aggregate(node: &Query) -> bool {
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
        && key.ty.find_map(Type::variable_id).is_none()
        && summarize.ty.find_map(Type::variable_id).is_none()
        && equivalent_type(row, &child.row)
        && equivalent_type(key_type, summary_key)
        && matches!(table.as_ref(), Type::Table(input) if equivalent_type(input, &child.row))
        && equivalent_type(output, &node.row)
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
        if !equivalent_type(&input.row, row) || input.depth > resources::limits().max_depth {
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
                        || !signed
                            && (node.row.find_map(Type::variable_id).is_some()
                                || !schema_matches_row(program, &node.row, node.schema.as_ref()))
                    {
                        return Ok(Invalid);
                    }
                    // Signed callbacks were already checked against their exact
                    // authored origins and live lexical callable descriptors.
                    let mappers = match &node.kind {
                        _ if signed => [None, None],
                        Plan::Aggregate(key, summarize, _) => {
                            if !checked_aggregate(node) {
                                return Ok(Invalid);
                            }
                            [Some(key), Some(summarize)]
                        }
                        Plan::Join {
                            left_key,
                            right_key,
                            ..
                        } => {
                            if !checked_join(node) {
                                return Ok(Invalid);
                            }
                            [Some(left_key), Some(right_key)]
                        }
                        _ => {
                            let Some(mapper) = checked_unary(node) else {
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
        for (value, child) in [(&left_input, left), (&right_input, right)] {
            if !matches!(value, V::Table(table) if schema_matches_row(eval.p, &child.row, table.schema().as_ref()))
            {
                return Err(invariant(
                    span,
                    "query join received a foreign input schema",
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
