//! Transfer contextual work to the existing VM and resume the shared native
//! cursor exactly once. Explicit force owns the authored Finish; its internal
//! child demands never claim another Execute or a separate machine.
use super::super::{
    call_args::CallArgs,
    contexts::{self, ContextCursor, ContextStep, Demand, PendingReturn},
};
use super::{
    native_demand::{NativeFamily, NativeStep},
    *,
};
use crate::{hir::executable::ContextSite, hir_eval::resources};

pub(super) struct ContextReturn {
    caller: Activation,
    force: ReturnSite,
    expected_base: usize,
    expected_scopes: usize,
    token: PendingReturn,
    child: Child,
    _storage: resources::MemoryReservation,
}

pub(super) struct ContextNativeReturn {
    token: PendingReturn,
    child: NativeChild,
    _storage: resources::MemoryReservation,
}

const _: () = assert!(size_of::<ContextNativeReturn>() <= size_of::<ContextReturn>());

enum NativeChild {
    Callback { mark: usize, frame_free: bool },
    Force,
}

enum Child {
    Block {
        target: ActionBlock,
        lease: BlockLease,
        _hold: Rc<Action>,
    },
    Callback {
        mark: usize,
        application_frame_free: bool,
        continuation_frame_free: bool,
    },
}

impl Machine<'_> {
    pub(super) fn construct_context(
        &mut self,
        eval: &mut Eval<'_>,
        site: ContextSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.op && call.span() == span)
            .ok_or_else(|| invariant(span, "missing verified context constructor origin"))?;
        if let Some(function) = site.callback {
            let (Some(callee), Some(&operand)) = (args.iter().next(), call.operands().first())
            else {
                return Err(invariant(span, "missing checked context callback operand"));
            };
            self.check_context_callback(callee, function, &eval.p.node(operand).ty, span)?;
        }
        if ContextSite::leaf(site.op) {
            eval.record(Event::VmNativeHostConstructorCall);
        }
        eval.record(Event::DirectValueBuffer);
        let mut value =
            eval.invoke_kernel_call(site.origin, &call, self.active.env, args.into_vec())?;
        if site.op == crate::hir::CoreOp::Absent {
            if !matches!(&value, V::Optional(None)) {
                return Err(invariant(
                    span,
                    "checked absence returned a different value",
                ));
            }
        } else if ContextSite::leaf(site.op) {
            let valid = matches!((&value, site.op), (V::Action(action), crate::hir::CoreOp::IoRead)
                if matches!(action.as_ref(), Action::IoRead(_)))
                || matches!((&value, site.op), (V::Action(action), crate::hir::CoreOp::IoPrint)
                    if matches!(action.as_ref(), Action::IoPrint(_)));
            if !valid {
                return Err(invariant(
                    span,
                    "guarded contextual constructor lost its leaf",
                ));
            }
        } else {
            eval.install_context_owner(&mut value, site, span)?;
        }
        self.put(dest, value, span)?;
        Ok(())
    }

    pub(super) fn start_context_force(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        action: Rc<Action>,
        span: Span,
    ) -> R<()> {
        let force = self
            .image
            .code
            .context_force_site(self.active.function, at)
            .filter(|site| self.active.pc == site.resume)
            .ok_or_else(|| invariant(span, "context force lost its authored destination"))?;
        self.scopes
            .last_mut()
            .ok_or_else(|| invariant(span, "missing verified context force scope"))?
            .builtin = true;
        // The authored Execute was charged by the caller. Match the actual
        // execute protocol and the cursor's with_expression entry separately.
        eval.before_force(span)?;
        eval.enter_expression(span)?;
        eval.record(Event::VmContextActionForced);
        self.advance_context(eval, force, ContextCursor::new(action, span, true), span)
    }

    pub(super) fn advance_context(
        &mut self,
        eval: &mut Eval<'_>,
        force: ReturnSite,
        cursor: ContextCursor,
        span: Span,
    ) -> R<()> {
        let mut cursor = cursor;
        loop {
            match cursor.step(eval)? {
                ContextStep::Done(value) => {
                    // Leave the native cursor's depth lease before the outer
                    // execute checkpoint and its authored Finish.
                    eval.depth -= 1;
                    crate::hir_eval::cancellation::checkpoint(span)?;
                    self.put(force.dest, value, span)?;
                    eval.record(Event::VmContextActionReturned);
                    return Ok(());
                }
                ContextStep::Request(Demand::Force(V::Action(action)), token)
                    if super::super::host_leaf::operation(action.as_ref()).is_some() =>
                {
                    // This leaf cannot invoke Flux. Consume it in the shared
                    // checked host adapter, not via recursive force or replay.
                    eval.record(Event::VmContextChildEntered);
                    let value = eval.execute_context_leaf(&action, token.at)?;
                    eval.record(Event::VmContextChildReturned);
                    cursor = token.accept(Ok(value))?;
                }
                ContextStep::Request(Demand::Force(V::Action(action)), token)
                    if matches!(action.as_ref(), Action::DataFold(_)) =>
                {
                    let at = token.at;
                    eval.record(Event::VmContextChildEntered);
                    let step = super::data_fold_demand::prepare_data_fold(eval, action, at)?;
                    if let NativeStep::Done(value) = step {
                        eval.record(Event::VmDataFoldPublication);
                        eval.record(Event::VmContextChildReturned);
                        cursor = token.accept(Ok(value))?;
                    } else {
                        let storage = resources::reserve_for::<ContextReturn>(1)
                            .map_err(|why| error(at, why))?;
                        let Some(next) = self.advance_context_native(
                            eval,
                            force,
                            NativeFamily::DataFold,
                            step,
                            Box::new(ContextNativeReturn {
                                token,
                                child: NativeChild::Force,
                                _storage: storage,
                            }),
                            at,
                        )?
                        else {
                            return Ok(());
                        };
                        cursor = next;
                    }
                }
                ContextStep::Request(demand, token) => {
                    let Some(next) = self.enter_context_child(eval, force, demand, token)? else {
                        return Ok(());
                    };
                    cursor = next;
                }
            }
        }
    }

    fn enter_context_child(
        &mut self,
        eval: &mut Eval<'_>,
        force: ReturnSite,
        demand: Demand,
        token: PendingReturn,
    ) -> R<Option<ContextCursor>> {
        let child_span = token.resume_at;
        let storage =
            resources::reserve_for::<ContextReturn>(1).map_err(|why| error(child_span, why))?;
        let mut return_shape = None;
        let (function, env, child) = match demand {
            Demand::Force(V::Action(hold)) => {
                let Action::Block { expr, env: parent } = hold.as_ref() else {
                    return Err(invariant(
                        child_span,
                        "context requested a non-owned action leaf",
                    ));
                };
                let target = self
                    .image
                    .action(*expr)
                    .and_then(|function| self.image.code.action_block(function))
                    .filter(|target| target.scope == *expr)
                    .ok_or_else(|| {
                        invariant(child_span, "context child has no checked action body")
                    })?;
                // An implicit cursor edge has no authored Execute charge.
                // The normal block lease performs the two original polls
                // and checks the active effect depth on every actual force.
                let inherited = parent.linked_frame().unwrap_or(0);
                self.check_inherited_evidence(eval, target.function, inherited, child_span)?;
                self.check_constructor_evidence(
                    eval,
                    target.function,
                    inherited,
                    false,
                    child_span,
                )?;
                let (env, lease) = enter_block(eval, target, parent.clone(), token.at, false)?;
                eval.record(Event::VmContextChildEntered);
                (
                    target.function,
                    env,
                    Child::Block {
                        target,
                        lease,
                        _hold: hold,
                    },
                )
            }
            Demand::Force(_) => {
                return Err(invariant(
                    child_span,
                    "verified context force lost its action value",
                ));
            }
            Demand::Invoke {
                plan,
                function,
                argument,
            } => {
                let (site, signature) = contexts::checked_callback(&plan, child_span)?;
                let Type::Fun(input, output) = signature else {
                    return Err(invariant(
                        child_span,
                        "invalid checked context callback signature",
                    ));
                };
                let action_map =
                    site.is_dynamic_action() && super::captura::is_saturated_action_map(&function);
                let target = if site.is_dynamic_action() {
                    if !self.image.code.generic_calls() || !site.owns_dynamic_origin(eval.p) {
                        return Err(invariant(
                            child_span,
                            "dynamic Action has no verified constructor origin",
                        ));
                    }
                    if matches!(&function, V::Fun(fun) if matches!(fun.code, Function::OrderedCarrier(_)))
                    {
                        let mark = eval.frames.len();
                        let frame_free = Eval::application_frame_free(&function, 1, Some(output));
                        let step = super::ordered_traversal::prepare_adapter(
                            eval,
                            (&function, argument),
                            signature,
                            child_span,
                        )?;
                        eval.record(Event::VmContextCallbackEntered);
                        return self.advance_context_native(
                            eval,
                            force,
                            NativeFamily::OrderedCarrier,
                            step,
                            Box::new(ContextNativeReturn {
                                token,
                                child: NativeChild::Callback { mark, frame_free },
                                _storage: storage,
                            }),
                            child_span,
                        );
                    }
                    if let Some(demand) =
                        self.checked_core_demand(eval.p, &function, signature, child_span)?
                    {
                        let mark = eval.frames.len();
                        let frame_free = Eval::application_frame_free(&function, 1, Some(output));
                        eval.record(Event::VmContextCallbackEntered);
                        let (family, step) = self.prepare_core_demand(
                            eval,
                            demand,
                            (function, argument),
                            signature,
                            false,
                            child_span,
                        )?;
                        return self.advance_context_native(
                            eval,
                            force,
                            family,
                            step,
                            Box::new(ContextNativeReturn {
                                token,
                                child: NativeChild::Callback { mark, frame_free },
                                _storage: storage,
                            }),
                            child_span,
                        );
                    }
                    if action_map {
                        None
                    } else {
                        self.checked_native_callable(eval, &function, signature, child_span)?
                    }
                } else {
                    let target = site.callback.ok_or_else(|| {
                        invariant(
                            child_span,
                            "context demand has no executable callback owner",
                        )
                    })?;
                    self.check_context_callback(&function, target, signature, child_span)?;
                    Some(target)
                };
                let mark = eval.frames.len();
                let frame_free = Eval::application_frame_free(&function, 1, Some(output));
                let pending = if action_map {
                    Evaluation::Value(Self::prepare_action_map(
                        eval,
                        (function, argument),
                        signature,
                        site.origin,
                        child_span,
                        None,
                    )?)
                } else {
                    let arguments = if matches!(&function, V::Fun(fun) if matches!(fun.code, Function::Core(..)))
                    {
                        eval.record(Event::UnaryValueBuffer);
                        CallArgs::Owned(vec![argument])
                    } else {
                        CallArgs::unary(argument)
                    };
                    eval.prepare_apply(
                        function,
                        arguments,
                        Some(CallArgs::unary((**input).clone())),
                        Some((**output).clone()),
                        child_span,
                        None,
                    )?
                };
                let (body, env) = match pending {
                    Evaluation::Value(value) if site.is_dynamic_action() => {
                        eval.finish_frame_scope(mark, &value, |_| frame_free);
                        eval.finish_frame_scope(mark, &value, |_| frame_free);
                        eval.record(Event::VmContextCallbackEntered);
                        eval.record(Event::VmContextCallbackReturned);
                        return token.accept(Ok(value)).map(Some);
                    }
                    Evaluation::Next(body, env) | Evaluation::Guarded(body, env) => (body, env),
                    Evaluation::ShapeReturn(body, env, shape) if site.is_dynamic_action() => {
                        return_shape = Some(shape);
                        eval.record(Event::VmShapeCall);
                        (body, env)
                    }
                    _ => {
                        return Err(invariant(
                            child_span,
                            "verified context callback left its admitted call phase",
                        ))
                    }
                };
                let target = target
                    .filter(|target| self.image.body(body) == Some(*target))
                    .ok_or_else(|| {
                        invariant(
                            child_span,
                            "verified context callback resolved to another body",
                        )
                    })?;
                let application_frame_free =
                    frame_free || eval.frame_free_at(&eval.p.node(body).ty, env);
                eval.record(Event::VmContextCallbackEntered);
                (
                    target,
                    env,
                    Child::Callback {
                        mark,
                        application_frame_free,
                        continuation_frame_free: frame_free,
                    },
                )
            }
        };
        let expected_base = self.regs.len();
        let expected_scopes = self.scopes.len();
        let next = self
            .image
            .start(function, env, expected_base, expected_scopes);
        let caller = std::mem::replace(&mut self.active, next);
        self.entering_mark = Some(eval.frames.len());
        self.returns.push_context(
            Box::new(ContextReturn {
                caller,
                force,
                expected_base,
                expected_scopes,
                token,
                child,
                _storage: storage,
            }),
            child_span,
        )?;
        if let Some(shape) = return_shape {
            self.hold_shape_return(self.returns.depth(), shape)?;
        }
        Ok(None)
    }

    pub(super) fn return_context(
        &mut self,
        eval: &mut Eval<'_>,
        packet: ContextReturn,
        value: V,
        span: Span,
    ) -> R<()> {
        let ContextReturn {
            caller,
            force,
            expected_base,
            expected_scopes,
            token,
            child,
            _storage: storage,
        } = packet;
        if !self.at_context_force(&caller, force, token.at)
            || self.active.base != expected_base
            || self.active.scopes_base != expected_scopes
        {
            return Err(invariant(
                span,
                "context child returned to a different checked owner",
            ));
        }
        let value = match child {
            Child::Block {
                target,
                lease,
                _hold,
            } => {
                if self.active.function != target.function {
                    return Err(invariant(
                        span,
                        "context force returned from a different action owner",
                    ));
                }
                let value = finish_block(eval, lease, Ok(value))?;
                eval.record(Event::VmNestedActionReturned);
                eval.record(Event::VmContextChildReturned);
                value
            }
            Child::Callback {
                mark,
                application_frame_free,
                continuation_frame_free,
            } => {
                if self.active_is_action() {
                    return Err(invariant(
                        span,
                        "an action body cannot return as a contextual callback",
                    ));
                }
                eval.finish_frame_scope(mark, &value, |_| application_frame_free);
                // invoke_context has the same outer typed frame scope as its
                // synchronous driver even when preparation is already closed.
                eval.finish_frame_scope(mark, &value, |_| continuation_frame_free);
                eval.record(Event::VmContextCallbackReturned);
                value
            }
        };
        self.regs.truncate(self.active.base);
        self.active = caller;
        let at = token.at;
        let cursor = token.accept(Ok(value))?;
        drop(storage);
        self.advance_context(eval, force, cursor, at)
    }

    pub(super) fn complete_context_native(
        &mut self,
        eval: &mut Eval<'_>,
        force: ReturnSite,
        packet: ContextNativeReturn,
        value: V,
    ) -> R<(ContextCursor, Span)> {
        let ContextNativeReturn {
            token,
            child,
            _storage: storage,
        } = packet;
        if !self.at_context_force(&self.active, force, token.at) {
            return Err(invariant(
                token.at,
                "native context callback returned to a foreign force",
            ));
        }
        let at = token.at;
        match child {
            NativeChild::Callback { mark, frame_free } => {
                eval.finish_frame_scope(mark, &value, |_| frame_free);
                eval.finish_frame_scope(mark, &value, |_| frame_free);
                eval.record(Event::VmContextCallbackReturned);
            }
            NativeChild::Force => eval.record(Event::VmContextChildReturned),
        }
        let cursor = token.accept(Ok(value))?;
        drop(storage);
        Ok((cursor, at))
    }

    fn at_context_force(&self, caller: &Activation, force: ReturnSite, span: Span) -> bool {
        let Some(at) = force.resume.0.checked_sub(1).map(Pc) else {
            return false;
        };
        caller.function == force.caller
            && caller.pc == force.resume
            && self.image.code.context_force_site(caller.function, at) == Some(force)
            && self
                .image
                .code
                .code
                .get(at.0 as usize)
                .is_some_and(|op| self.image.code.span(op.source) == span)
    }

    fn check_context_callback(
        &self,
        callee: &V,
        target: FunctionId,
        signature: &Type,
        span: Span,
    ) -> R<()> {
        let V::Fun(value) = callee else {
            return Err(invariant(
                span,
                "verified context callback is not a callable",
            ));
        };
        let Function::User { descriptor, .. } = &value.code else {
            return Err(invariant(
                span,
                "verified context callback is not a Flux body",
            ));
        };
        if self.image.body(descriptor.body) != Some(target)
            || descriptor.formals.len() != 1
            || descriptor.shape_contract.is_some()
            || descriptor.open_rows
            || value.bound.is_some()
            || &descriptor.declared != signature
            || value
                .instance
                .as_ref()
                .is_some_and(|instance| instance != signature)
        {
            return Err(invariant(
                span,
                "checked context callback provenance or signature changed",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
