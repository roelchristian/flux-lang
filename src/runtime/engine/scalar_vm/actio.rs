//! The action segment of Reditus' one logical ordered return stack.
use super::*;
use crate::hir_eval::value::ActionFlavor;

pub(super) type PendingForce = (usize, Option<BlockReturn>);

pub(super) enum ForceSlots<'a> {
    Disabled,
    Inline(&'a mut Option<(usize, BlockReturn)>),
    Tracked(&'a mut TrackedVec<PendingForce>),
}

impl ForceSlots<'_> {
    pub(super) fn live_len(&self) -> usize {
        match self {
            Self::Disabled => 0,
            Self::Inline(slot) => usize::from(slot.is_some()),
            Self::Tracked(slots) => {
                slots.len() - usize::from(slots.last().is_some_and(|(_, value)| value.is_none()))
            }
        }
    }

    pub(super) fn prepare(&mut self, ordinary_depth: usize, span: Span) -> R<()> {
        match self {
            Self::Inline(slot) if slot.is_none() => Ok(()),
            Self::Tracked(slots) => slots
                .try_push((ordinary_depth, None))
                .map_err(|why| error(span, why)),
            _ => Err(invariant(
                span,
                "action continuation exceeds verified extent",
            )),
        }
    }

    pub(super) fn publish(&mut self, ordinary_depth: usize, resume: BlockReturn) {
        match self {
            Self::Inline(slot) => {
                debug_assert!(slot.is_none());
                **slot = Some((ordinary_depth, resume));
            }
            Self::Tracked(slots) => {
                let (depth, slot) = slots.last_mut().expect("reserved force continuation");
                debug_assert_eq!(*depth, ordinary_depth);
                debug_assert!(slot.is_none());
                *slot = Some(resume);
            }
            Self::Disabled => unreachable!("no force continuation was admitted"),
        }
    }

    pub(super) fn pop_at(&mut self, ordinary_depth: usize) -> Option<BlockReturn> {
        match self {
            Self::Inline(slot)
                if slot
                    .as_ref()
                    .is_some_and(|(depth, _)| *depth == ordinary_depth) =>
            {
                slot.take().map(|(_, value)| value)
            }
            Self::Tracked(slots)
                if slots
                    .last()
                    .is_some_and(|(depth, slot)| *depth == ordinary_depth && slot.is_some()) =>
            {
                slots.pop().and_then(|(_, value)| value)
            }
            _ => None,
        }
    }
}

impl Machine<'_> {
    pub(super) fn actio(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        scope: ExprId,
        op: ActionInstruction,
        span: Span,
    ) -> R<()> {
        match op {
            ActionInstruction::Body(layout) => {
                if self.image.code.functions[self.active.function.0 as usize].origin
                    != (Origin::ActionBody { scope })
                    || eval.block_layout(scope, span)? != layout
                {
                    return Err(invariant(
                        span,
                        "plain-action activation does not own its block",
                    ));
                }
                if self.active.scopes_base != 0 {
                    eval.record(Event::VmNestedActionEntered);
                }
            }
            ActionInstruction::Suspend { dest, function } => {
                self.image.single_block(function, scope, span)?;
                let env = eval.capture_environment(scope, self.active.env);
                self.put(
                    dest,
                    V::Action(Rc::new(Action::Block { expr: scope, env })),
                    span,
                )?;
                eval.record(Event::VmNestedActionConstructed);
            }
            ActionInstruction::Force { action, .. } => {
                self.force_action(eval, at, action, None, span)?
            }
        }
        Ok(())
    }

    pub(super) fn force_action(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        action: Reg,
        closed_target: Option<FunctionId>,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "verified force operand is not an action");
        let hold = match self.take(action, span)? {
            V::Action(hold) => hold,
            V::ComposedAction(flavor, hold) if closed_target.is_none() => {
                let origin = self.image.code.code[at.0 as usize].source;
                let ExprKind::Call(_, operands) = &eval.p.node(origin).kind else {
                    return Err(invalid());
                };
                let [operand] = operands.as_slice() else {
                    return Err(invalid());
                };
                let ty = &eval.p.node(*operand).ty;
                match flavor {
                    ActionFlavor::Result if ty.actres_parts().is_some() => hold,
                    ActionFlavor::Optional if ty.actopt_item().is_some() => hold,
                    _ => return Err(invalid()),
                }
            }
            _ => return Err(invalid()),
        };
        // Match the checked core Execute charge before the force pre-check.
        eval.tick(span)?;
        if eval.effects == 0 {
            return Err(error(
                span,
                "execution is only permitted inside an effect block",
            ));
        }
        let factory = self.image.code.factory_force_target(at);
        if let Some((caller, block)) = factory {
            if caller != self.active.function
                || closed_target.is_some()
                || !matches!(hold.as_ref(), Action::Block { expr, .. } if *expr == block.scope)
            {
                return Err(invariant(
                    span,
                    "force lost its checked local factory action",
                ));
            }
        } else if closed_target.is_none() {
            match hold.as_ref() {
                Action::Context(_) => return self.start_context_force(eval, at, hold, span),
                Action::DataFold(_) => return self.start_data_fold_force(eval, at, hold, span),
                action if super::super::host_leaf::operation(action).is_some() => {
                    let site = self
                        .image
                        .code
                        .context_force_site(self.active.function, at)
                        .filter(|site| self.active.pc == site.resume)
                        .ok_or_else(|| invariant(span, "host leaf lost its checked destination"))?;
                    self.scopes
                        .last_mut()
                        .ok_or_else(|| invariant(span, "missing checked host force scope"))?
                        .builtin = true;
                    let value = eval.execute_context_leaf(&hold, span)?;
                    return self.put(site.dest, value, span);
                }
                _ => {}
            }
        }
        let Action::Block { expr, env: parent } = hold.as_ref() else {
            return Err(invariant(span, "verified force lost its authored block"));
        };
        let block = if let Some(function) = closed_target {
            self.image
                .code
                .nested_action(*expr)
                .filter(|body| body.function == function)
        } else {
            self.image
                .action(*expr)
                .and_then(|function| self.image.code.action_block(function))
        }
        .filter(|block| factory.is_none_or(|(_, expected)| *block == expected))
        .ok_or_else(|| invariant(span, "missing verified nested action body"))?;
        // A suspended body introduces no new type substitution. Its fresh
        // lexical frame inherits exactly this retained capture environment.
        let inherited = parent.linked_frame().unwrap_or(0);
        self.check_inherited_evidence(eval, block.function, inherited, span)?;
        self.check_constructor_evidence(eval, block.function, inherited, false, span)?;
        self.prepare_return_instance(eval, at, block.function, span)?;
        let ReturnSite {
            caller,
            dest,
            resume,
        } = self.checked_call_return_site(eval, block.function, inherited, at, span)?;
        debug_assert_eq!(caller, self.active.function);
        self.returns.prepare_force(span)?;
        self.scopes
            .last_mut()
            .ok_or_else(|| invariant(span, "missing verified force scope"))?
            .builtin = true;
        let (env, lease) = enter_block(eval, block, parent.clone(), span, false)?;
        let next = self
            .image
            .start(block.function, env, self.regs.len(), self.scopes.len());
        self.active.pc = resume;
        let caller = std::mem::replace(&mut self.active, next);
        // The explicit force still owns its caller scope. Only the body
        // starts after entering the fresh frame.
        self.entering_mark = Some(eval.frames.len());
        self.returns.push_force(BlockReturn {
            caller,
            dest,
            target: block,
            lease,
            _action: hold,
        });
        Ok(())
    }
}
