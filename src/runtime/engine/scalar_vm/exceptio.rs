use super::{constructio::BlockLease, *};
use crate::{
    hir::{executable::ControlEdge, BoundaryId},
    hir_eval::{
        engine::control::{succeeded, Failure},
        resources,
    },
};

pub(super) struct BoundaryLease {
    boundary: BoundaryId,
    dest: Reg,
    join: Pc,
    floor: usize,
    scopes: usize,
    tuples: usize,
    aggregates: usize,
    frame_mark: usize,
    _memory: resources::MemoryReservation,
}

impl Machine<'_> {
    fn set_arm_env(&mut self, owner: ExprId, env: usize, span: Span) -> R<()> {
        let lease = BlockLease {
            activation: self.active.base,
            owner,
            parent_env: self.active.env,
            boundary: None,
        };
        self.construction(span)?
            .blocks
            .try_push(lease)
            .map_err(|why| error(span, why))?;
        self.active.env = env;
        Ok(())
    }

    fn transfer(
        &mut self,
        eval: &mut Eval<'_>,
        target: BoundaryId,
        fault: Rc<Failure>,
        span: Span,
    ) -> R<()> {
        let base = self.active.base;
        let (lease, parent) = loop {
            let block = self
                .construction(span)?
                .blocks
                .pop()
                .filter(|block| block.activation == base)
                .ok_or_else(|| invariant(span, "lexical failure escaped its active function"))?;
            if let Some(lease) = block.boundary {
                if lease.boundary != target {
                    return Err(invariant(
                        span,
                        "failure targeted a foreign lexical boundary",
                    ));
                }
                break (lease, block.parent_env);
            }
        };
        while self.scopes.len() > lease.scopes {
            self.exit_expression(eval, span)?;
        }
        self.entering_mark = None;
        self.tuples.truncate(lease.tuples);
        self.unwind_aggregates(lease.aggregates);
        for temporary in lease.floor..self.regs.len() {
            if let Some(value) = self.regs.get_mut(temporary) {
                *value = None;
            }
        }
        self.active.env = parent;
        self.put(lease.dest, V::Outcome(Err(fault)), span)?;
        self.active.pc = lease.join;
        eval.record(Event::VmBoundaryCaught);
        Ok(())
    }

    #[inline(never)]
    pub(super) fn control_edge(
        &mut self,
        eval: &mut Eval<'_>,
        owner: ExprId,
        op: ControlEdge,
        span: Span,
    ) -> R<()> {
        let node = eval.p.node(owner);
        match op {
            ControlEdge::Arm { index, value, next } => {
                let input = self.take(value, span)?;
                let (env, recovery) = match &node.kind {
                    ExprKind::Match { arms, .. } => {
                        let arm = arms
                            .get(usize::from(index))
                            .ok_or_else(|| invariant(span, "missing verified match arm"))?;
                        (
                            eval.select_match(arm, &input, self.active.env, span)?,
                            false,
                        )
                    }
                    ExprKind::Recover { arms, .. } => {
                        let V::Outcome(Err(fault)) = &input else {
                            return Err(invariant(
                                span,
                                "unselected recovery value lacks a failure",
                            ));
                        };
                        let arm = arms
                            .get(usize::from(index))
                            .ok_or_else(|| invariant(span, "missing verified recovery arm"))?;
                        (
                            eval.select_recovery(arm, fault, self.active.env, span)?,
                            true,
                        )
                    }
                    _ => return Err(invariant(span, "verified arm has a foreign owner")),
                };
                if let Some(env) = env {
                    self.set_arm_env(owner, env, span)?;
                    self.entering_mark = Some(self.exit_expression(eval, span)?.mark);
                    if recovery {
                        eval.record(Event::VmRecoverDispatched);
                        eval.record(Event::VmRecoverSelected);
                    } else {
                        eval.record(Event::VmMatchDispatched);
                        eval.record(Event::VmMatchSelected);
                    }
                } else {
                    self.put(value, input, span)?;
                    self.active.pc = next;
                }
            }
            ControlEdge::UnwrapSuccess { value, dest, join } => match self.take(value, span)? {
                V::Outcome(Ok(value)) => {
                    self.put(dest, value.as_ref().clone(), span)?;
                    self.end_value(eval, dest, span)?;
                    self.active.pc = join;
                    eval.record(Event::VmRecoverSuccess);
                }
                failed @ V::Outcome(Err(_)) => self.put(value, failed, span)?,
                _ => return Err(invariant(span, "checked recovery operand was not Result")),
            },
            ControlEdge::Exhausted => {
                return Err(invariant(
                    span,
                    match &node.kind {
                        ExprKind::Match { .. } => "checked match did not cover the scrutinee",
                        _ => "checked recovery did not cover the failure variant",
                    },
                ))
            }
            ControlEdge::Open {
                layout,
                dest,
                join,
                floor,
            } => {
                let ExprKind::Fallible { boundary, .. } = &node.kind else {
                    return Err(invariant(span, "boundary has a foreign lexical owner"));
                };
                if eval.block_layout(owner, span)? != layout {
                    return Err(invariant(span, "verified boundary layout differs"));
                }
                let memory =
                    resources::reserve_for::<BoundaryLease>(1).map_err(|why| error(span, why))?;
                let parent_env = self.active.env;
                let frame_mark = eval.frames.len();
                let env = eval.block_frame(owner, LexicalEnv::Linked(parent_env), span)?;
                let lease = BlockLease {
                    activation: self.active.base,
                    owner,
                    parent_env,
                    boundary: Some(Box::new(BoundaryLease {
                        boundary: *boundary,
                        dest,
                        join,
                        floor: self.index(floor, span)?,
                        scopes: self.scopes.len(),
                        tuples: self.tuples.len(),
                        aggregates: self.aggregate_height(),
                        frame_mark,
                        _memory: memory,
                    })),
                };
                self.construction(span)?
                    .blocks
                    .try_push(lease)
                    .map_err(|why| error(span, why))?;
                self.active.env = env;
            }
            ControlEdge::Success { value, dest } => {
                let block = self.current_block(owner, span)?;
                let lease = block
                    .boundary
                    .as_ref()
                    .filter(|lease| lease.dest == dest)
                    .ok_or_else(|| invariant(span, "verified boundary lacks a success lease"))?;
                let mark = lease.frame_mark;
                let parent = block.parent_env;
                self.construction(span)?.blocks.pop();
                let value = self.take(value, span)?;
                let crate::types::Type::Result(ok, _) = &node.ty else {
                    return Err(invariant(span, "verified boundary lacks a Result type"));
                };
                let env = self.active.env;
                eval.finish_frame_scope(mark, &value, |eval| eval.frame_free_at(ok, env));
                self.active.env = parent;
                self.put(dest, succeeded(value), span)?;
                eval.record(Event::VmBoundarySuccess);
            }
            ControlEdge::Raise { payload } => {
                let ExprKind::Raise { boundary, .. } = &node.kind else {
                    return Err(invariant(span, "verified raise has a foreign owner"));
                };
                let value = self.take(payload, span)?;
                eval.record(Event::VmRaise);
                self.transfer(
                    eval,
                    *boundary,
                    Failure::new(Rc::new(value), span, None),
                    span,
                )?;
            }
            ControlEdge::Propagate { value, dest } => {
                let ExprKind::Propagate { boundary, .. } = &node.kind else {
                    return Err(invariant(span, "verified propagation has a foreign owner"));
                };
                match self.take(value, span)? {
                    V::Outcome(Ok(value)) => self.put(dest, value.as_ref().clone(), span)?,
                    V::Outcome(Err(mut f)) => {
                        Rc::make_mut(&mut f).propagations.push(span);
                        eval.record(Event::VmPropagate);
                        self.transfer(eval, *boundary, f, span)?;
                    }
                    _ => {
                        return Err(invariant(
                            span,
                            "checked propagation operand was not Result",
                        ))
                    }
                }
            }
        }
        Ok(())
    }
}
