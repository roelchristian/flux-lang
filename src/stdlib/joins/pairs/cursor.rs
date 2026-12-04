//! Move-only equijoin execution. Keys are requested at their canonical point;
//! indexes, pair ordering, reservations and materialization remain shared.
use super::*;
use crate::hir::CoreOp;
use crate::hir_eval::{key_with_budget, KEY_WORK_LIMIT};
use crate::types::Type;

struct Keys {
    callback: V,
    table: Rc<Table>,
    input: Type,
    output: Type,
    column: Option<usize>,
    projection_only: bool,
}

impl Keys {
    fn new(
        callback: V,
        table: Rc<Table>,
        input: Type,
        output: Type,
        projection_only: bool,
    ) -> Self {
        let column = (resources::optimized() && table.columnar())
            .then(|| table.projection_slot(&callback))
            .flatten();
        Self {
            callback,
            table,
            input,
            output,
            column,
            projection_only,
        }
    }
}

pub(in crate::hir_eval) struct KeyRequest {
    pub(in crate::hir_eval) callback: V,
    pub(in crate::hir_eval) argument: V,
    pub(in crate::hir_eval) input: Type,
    pub(in crate::hir_eval) output: Type,
    pub(in crate::hir_eval) span: Span,
    pub(in crate::hir_eval) projection_only: bool,
}

pub(in crate::hir_eval) enum JoinStep {
    Done(V),
    Call(KeyRequest),
}

enum Stage {
    RightIndex {
        index: Index,
        next: usize,
    },
    RightKeys {
        keys: Vec<TrackedKey>,
        _memory: MemoryReservation,
        next: usize,
    },
    LeftIndex {
        index: Index,
        keys: Vec<TrackedKey>,
        _memory: MemoryReservation,
        next: usize,
    },
    LeftProbe {
        index: Index,
        next: usize,
        matched: Option<(Vec<bool>, MemoryReservation)>,
    },
    Done,
}

pub(in crate::hir_eval) struct JoinCursor {
    operation: CoreOp,
    left: Keys,
    right: Keys,
    schema: Option<Rc<TableSchema>>,
    stage: Stage,
    output: Plan,
    selected: Tracked<usize>,
    budget: usize,
    allowance: Option<usize>,
    span: Span,
}

impl JoinCursor {
    /// Only the asynchronous VM driver retains this state beyond its native
    /// Rust call. Account both its inline header and the four owned checked
    /// witness trees; canonical indexes/keys/outputs retain separate leases.
    pub(in crate::hir_eval) fn retained_bytes(&self) -> crate::hir_eval::NumericResult<usize> {
        [
            &self.left.input,
            &self.left.output,
            &self.right.input,
            &self.right.output,
        ]
        .into_iter()
        .try_fold(std::mem::size_of::<Self>(), |bytes, ty| {
            bytes
                .checked_add(crate::hir_eval::engine::type_heap_bytes(ty)?)
                .ok_or(resources::TRACKED_MEMORY_LIMIT)
        })
    }

    /// The owning operation has already made its one canonical tick. No
    /// callbacks run while validating inputs or opening the first index.
    pub(in crate::hir_eval) fn open_after_tick(
        operation: CoreOp,
        args: Vec<V>,
        types: &[Type],
        output: (&Type, Option<&Rc<TableSchema>>),
        eval: &Eval<'_>,
        span: Span,
        projection_only: bool,
    ) -> R<Self> {
        if !matches!(
            operation,
            CoreOp::InnerJoin
                | CoreOp::LeftJoin
                | CoreOp::RightJoin
                | CoreOp::FullJoin
                | CoreOp::SemiJoin
                | CoreOp::AntiJoin
        ) {
            return Err(invariant(span, "invalid checked equijoin operation"));
        }
        let [left_fn, right_fn, V::Table(left), V::Table(right)] = <[V; 4]>::try_from(args)
            .map_err(|_| invariant(span, "join requires two key functions and two tables"))?
        else {
            return Err(invariant(
                span,
                "join requires two key functions and two tables",
            ));
        };
        let [Type::Fun(_, left_key), Type::Fun(_, right_key), Type::Table(left_ty), Type::Table(right_ty)] =
            types
        else {
            return Err(invariant(
                span,
                "join is missing checked argument witnesses",
            ));
        };
        if !crate::hir::executable::equivalent_type(left_key, right_key) {
            return Err(invariant(span, "join checked key witnesses differ"));
        }
        super::super::input_limit(&left, &right, span)?;
        if projection_only
            && (operation != CoreOp::InnerJoin
                || left.projection_slot(&left_fn).is_none()
                || right.projection_slot(&right_fn).is_none())
        {
            return Err(invariant(span, "invalid verified eager join projections"));
        }
        let schema = if matches!(operation, CoreOp::SemiJoin | CoreOp::AntiJoin) {
            None
        } else {
            Some(super::super::output_schema(eval, output.0, output.1, span)?)
        };
        let stage = if operation == CoreOp::RightJoin {
            let (keys, memory) = reserved(right.len(), span)?;
            Stage::RightKeys {
                keys,
                _memory: memory,
                next: 0,
            }
        } else {
            let paired = !matches!(operation, CoreOp::SemiJoin | CoreOp::AntiJoin);
            Stage::RightIndex {
                index: Index::new(right.len(), paired, span)?,
                next: 0,
            }
        };
        Ok(Self {
            operation,
            left: Keys::new(
                left_fn,
                left,
                left_ty.as_ref().clone(),
                left_key.as_ref().clone(),
                projection_only,
            ),
            right: Keys::new(
                right_fn,
                right,
                right_ty.as_ref().clone(),
                right_key.as_ref().clone(),
                projection_only,
            ),
            schema,
            stage,
            output: Plan::default(),
            selected: Tracked::default(),
            budget: KEY_WORK_LIMIT,
            allowance: None,
            span,
        })
    }

    fn request(&mut self, right: bool, index: usize, eval: &mut Eval<'_>) -> R<Option<KeyRequest>> {
        // Snapshot before row reification AND callback execution, exactly as
        // the original read_key. Do not recompute after the callback returns.
        self.allowance = Some(self.budget.min(resources::available_memory()));
        let plan = if right { &self.right } else { &self.left };
        if let Some(column) = plan.column {
            eval.tick(self.span)?;
            let value = plan
                .table
                .cell(index, column)
                .ok_or_else(|| invariant(self.span, "checked join column index out of bounds"))?;
            self.accept(eval, value)?;
            return Ok(None);
        }
        let argument = plan
            .table
            .get_tracked(index, self.span)?
            .ok_or_else(|| invariant(self.span, "checked join row index out of bounds"))?;
        Ok(Some(KeyRequest {
            callback: plan.callback.clone(),
            argument,
            input: plan.input.clone(),
            output: plan.output.clone(),
            span: self.span,
            projection_only: plan.projection_only,
        }))
    }

    pub(in crate::hir_eval) fn step(&mut self, eval: &mut Eval<'_>) -> R<JoinStep> {
        if self.allowance.is_some() {
            return Err(invariant(
                self.span,
                "join cursor advanced before accepting its key",
            ));
        }
        loop {
            match &self.stage {
                Stage::RightIndex { next, .. } | Stage::RightKeys { next, .. }
                    if *next < self.right.table.len() =>
                {
                    if let Some(request) = self.request(true, *next, eval)? {
                        return Ok(JoinStep::Call(request));
                    }
                }
                Stage::LeftIndex { next, .. } | Stage::LeftProbe { next, .. }
                    if *next < self.left.table.len() =>
                {
                    if let Some(request) = self.request(false, *next, eval)? {
                        return Ok(JoinStep::Call(request));
                    }
                }
                Stage::Done => {
                    return Err(invariant(self.span, "join cursor was already completed"))
                }
                _ => {
                    match std::mem::replace(&mut self.stage, Stage::Done) {
                        Stage::RightIndex { index, .. } => {
                            let matched = if self.operation == CoreOp::FullJoin {
                                let (mut values, memory) =
                                    reserved(self.right.table.len(), self.span)?;
                                values.resize(self.right.table.len(), false);
                                Some((values, memory))
                            } else {
                                None
                            };
                            self.stage = Stage::LeftProbe {
                                index,
                                next: 0,
                                matched,
                            };
                        }
                        Stage::RightKeys { keys, _memory, .. } => {
                            self.stage = Stage::LeftIndex {
                                index: Index::new(self.left.table.len(), true, self.span)?,
                                keys,
                                _memory,
                                next: 0,
                            };
                        }
                        Stage::LeftIndex {
                            index,
                            keys,
                            _memory,
                            ..
                        } => {
                            // RHS-major output follows AFTER all RHS and LHS
                            // callbacks. Each consumed key lease drops before
                            // the next RHS output admission, like into_iter.
                            for (right, key) in keys.into_iter().enumerate() {
                                if let Some((count, indices)) = index.matches(&key.key) {
                                    self.output.room(count, self.span)?;
                                    for left in indices {
                                        eval.tick(self.span)?;
                                        self.output.rows.push(Pair::matched(left, right));
                                    }
                                } else {
                                    self.output.push(Pair::no_left(right), self.span)?;
                                    eval.tick(self.span)?;
                                }
                            }
                            drop(index);
                            drop(_memory);
                            return self.finish();
                        }
                        Stage::LeftProbe { index, matched, .. } => {
                            if let Some((values, _memory)) = matched {
                                for (right, was_matched) in values.into_iter().enumerate() {
                                    if !was_matched {
                                        self.output.push(Pair::no_left(right), self.span)?;
                                        eval.tick(self.span)?;
                                    }
                                }
                            }
                            if matches!(self.operation, CoreOp::SemiJoin | CoreOp::AntiJoin) {
                                // The canonical membership index remains
                                // reserved while gather admits its selection.
                                let result = self.finish();
                                drop(index);
                                return result;
                            }
                            drop(index);
                            return self.finish();
                        }
                        Stage::Done => unreachable!("completed stage handled above"),
                    }
                }
            }
        }
    }

    pub(in crate::hir_eval) fn accept(&mut self, eval: &mut Eval<'_>, value: V) -> R<()> {
        let allowance = self
            .allowance
            .take()
            .ok_or_else(|| invariant(self.span, "join cursor has no pending key"))?;
        let mut available = allowance;
        let key = key_with_budget(&value, &mut available, 0).ok_or_else(|| {
            error(
                self.span,
                "join key exceeds supported hash complexity or resource limit",
            )
        })?;
        // KeyPlan::key dropped its returned value before read_key reserved
        // canonical key storage. Keep that release point on both drivers.
        drop(value);
        let used = allowance - available;
        let memory = resources::reserve(used).map_err(|why| error(self.span, why))?;
        self.budget -= used;
        let key = TrackedKey {
            key,
            _memory: memory,
        };
        match &mut self.stage {
            Stage::RightIndex { index, next } | Stage::LeftIndex { index, next, .. } => {
                index.insert(key, *next);
                *next += 1;
            }
            Stage::RightKeys { keys, next, .. } => {
                keys.push(key);
                *next += 1;
            }
            Stage::LeftProbe {
                index,
                next,
                matched,
            } => {
                let left = *next;
                if matches!(self.operation, CoreOp::SemiJoin | CoreOp::AntiJoin) {
                    if index.buckets.contains_key(&key.key) == (self.operation == CoreOp::SemiJoin)
                    {
                        self.selected.push(left, self.span)?;
                    }
                } else if let Some((count, indices)) = index.matches(&key.key) {
                    self.output.room(count, self.span)?;
                    for right in indices {
                        eval.tick(self.span)?;
                        if let Some((matched, _)) = matched {
                            matched[right] = true;
                        }
                        self.output.rows.push(Pair::matched(left, right));
                    }
                } else if matches!(self.operation, CoreOp::LeftJoin | CoreOp::FullJoin) {
                    self.output.push(Pair::no_right(left), self.span)?;
                    if self.operation == CoreOp::FullJoin {
                        eval.tick(self.span)?;
                    }
                }
                *next += 1;
            }
            Stage::Done => return Err(invariant(self.span, "completed join cannot accept a key")),
        }
        Ok(())
    }

    fn finish(&mut self) -> R<JoinStep> {
        if matches!(self.operation, CoreOp::SemiJoin | CoreOp::AntiJoin) {
            let selected = std::mem::take(&mut self.selected);
            return if let Some(memory) = selected.lease {
                self.left.table.gather(selected.rows, memory, self.span)
            } else {
                Ok(self.left.table.sliced(0, 0))
            }
            .map(JoinStep::Done);
        }
        let optional = match self.operation {
            CoreOp::InnerJoin => (false, false),
            CoreOp::LeftJoin => (false, true),
            CoreOp::RightJoin => (true, false),
            CoreOp::FullJoin => (true, true),
            _ => return Err(invariant(self.span, "invalid paired join operation")),
        };
        materialize(
            &self.left.table,
            &self.right.table,
            self.output.pairs(),
            optional,
            self.schema
                .as_ref()
                .ok_or_else(|| invariant(self.span, "join cursor lost output schema"))?
                .clone(),
            self.span,
        )
        .map(JoinStep::Done)
    }
}
