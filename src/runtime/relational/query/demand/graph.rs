//! Checked binary query demand. Admission memoizes identity, while execution
//! visits each occurrence in the original left-to-right order.
use super::*;
use crate::hir_eval::{
    joins::JoinCursor,
    resources::{TrackedMap, TrackedVec},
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
                    if usize::from(node.depth) != depth
                        || node.row.find_map(Type::variable_id).is_some()
                        || !schema_matches_row(program, &node.row, node.schema.as_ref())
                    {
                        return Ok(Invalid);
                    }
                    let mappers = match &node.kind {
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
