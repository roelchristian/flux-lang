//! Authored tuple application on the existing machine. Keep the fully
//! evaluated operand bundle and the intermediate return lease together.
use super::super::{call_args::CallArgs, evidence::result_type};
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::{
        equivalent_type, signature_instance_in, EmptyQueryApplication, EmptyQuerySuffixApplication,
        EmptyQueryTupleLimit, TuplePlan,
    },
    hir_eval::{resources, value::CallableOrigin},
};

#[derive(Clone, Copy)]
struct Site {
    owner: ReturnSite,
    at: Pc,
    plan: TuplePlan,
    source: ExprId,
    span: Span,
}

struct Bundle {
    values: resources::SharedValues<V>,
    next: usize,
}

struct Awaiting {
    caller: Activation,
    register_base: usize,
    scope_base: usize,
    mark: usize,
    frame_free: bool,
}

pub(super) struct TupleReturn {
    site: Site,
    bundle: Option<Bundle>,
    awaiting: Option<Awaiting>,
    _lease: resources::MemoryReservation,
}

pub(super) struct DynamicTuplePending {
    bundle: Bundle,
    types: std::vec::IntoIter<Type>,
    residual: Type,
    result: Type,
    span: Span,
}

impl DynamicTuplePending {
    pub(super) fn next(mut self, value: V) -> R<NativeStep> {
        let Some(actual) = self.types.next() else {
            return Ok(NativeStep::Done(value));
        };
        let argument = self.bundle.values[self.bundle.next].clone();
        self.bundle.next += 1;
        let request = NativeRequest::tuple_stage(
            value,
            &self.residual,
            argument,
            actual,
            self.span,
            (self.bundle.next == self.bundle.values.len()).then_some(&self.result),
        )?;
        let Type::Fun(_, output) = self.residual else {
            return Err(invariant(
                self.span,
                "tuple application lost its checked result",
            ));
        };
        self.residual = *output;
        Ok(NativeStep::Call(request, NativePending::Tuple(self)))
    }

    fn start(
        eval: &Eval<'_>,
        env: usize,
        site: Site,
        values: resources::SharedValues<V>,
        callable: V,
    ) -> R<NativeStep> {
        let invalid = || invariant(site.span, "invalid verified dynamic tuple operands");
        let source = eval.p.node(site.source);
        let ExprKind::Call(Target::Builtin(CoreOp::ApplyTuple), operands) = &source.kind else {
            return Err(invalid());
        };
        let [callee, tuple] = operands.as_slice() else {
            return Err(invalid());
        };
        let Type::Tuple(types) = eval.type_at(&eval.p.node(*tuple).ty, env) else {
            return Err(invalid());
        };
        if types.len() != values.len() {
            return Err(invalid());
        }
        let residual = eval.type_at(&eval.p.node(*callee).ty, env);
        let output = eval.type_at(&source.ty, env);
        let dyadic = match types.as_slice() {
            [first, second]
                if super::super::evidence::fun_arg(&residual, 0) == Some(first)
                    && super::super::evidence::fun_arg(&residual, 1) == Some(second)
                    && result_type(&residual, 2) == &output =>
            {
                NativeRequest::tuple_dyadic(
                    &callable,
                    &residual,
                    || [values[0].clone(), values[1].clone()],
                    site.span,
                )?
            }
            _ => None,
        };
        let mut pending = Self {
            bundle: Bundle { values, next: 0 },
            types: types.into_iter(),
            residual,
            result: output,
            span: site.span,
        };
        if let Some(request) = dyadic {
            pending.types = Vec::new().into_iter();
            return Ok(NativeStep::Call(request, NativePending::Tuple(pending)));
        }
        pending.next(callable)
    }
}

impl Machine<'_> {
    #[inline(never)]
    pub(super) fn start_tuple_application(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        plan: TuplePlan,
        args: CallArgs<V>,
        span: Span,
    ) -> R<()> {
        let (owner, query_application) = self
            .image
            .code
            .tuple_stage_site(self.active.function, at, plan)
            .ok_or_else(|| invariant(span, "missing verified tuple return site"))?;
        if owner.resume != self.active.pc {
            return Err(invariant(
                span,
                "staged tuple entered at another caller's Finish",
            ));
        }
        let CallArgs::Binary([callable, V::Tuple(values)]) = args else {
            return Err(invariant(
                span,
                "staged application lacks its checked tuple",
            ));
        };
        if values.len() != plan.width() {
            return Err(invariant(span, "staged tuple width changed"));
        }
        let site = Site {
            owner,
            at,
            plan,
            source: self.image.code.code[at.0 as usize].source,
            span,
        };
        if let Some(application) = query_application {
            return match application {
                EmptyQueryApplication::TupleLimit(proof) => {
                    self.apply_query_limit_tuple(eval, site, proof, values, callable)
                }
                EmptyQueryApplication::Suffix(proof) => {
                    self.apply_query_suffix_tuple(eval, site, proof, values, callable)
                }
                _ => Err(invariant(span, "invalid verified query tuple application")),
            };
        }
        if let TuplePlan::StreamFold {
            operation, prefix, ..
        } = plan
        {
            return self.apply_fold_tuple(eval, site, values, callable, (operation, prefix));
        }
        if matches!(plan, TuplePlan::Dynamic { .. }) {
            let step = DynamicTuplePending::start(eval, self.active.env, site, values, callable)?;
            return self.advance_native(eval, owner, NativeFamily::Tuple, step, None, span);
        }
        self.advance_tuple_application(eval, site, Bundle { values, next: 0 }, callable, None)
    }

    fn apply_query_suffix_tuple(
        &mut self,
        eval: &mut Eval<'_>,
        site: Site,
        proof: EmptyQuerySuffixApplication,
        values: resources::SharedValues<V>,
        mut callable: V,
    ) -> R<()> {
        let span = site.span;
        let invalid = || invariant(span, "invalid verified symbolic query suffix tuple");
        let source = eval.p.node(site.source);
        let ExprKind::Call(Target::Builtin(CoreOp::ApplyTuple), operands) = &source.kind else {
            return Err(invalid());
        };
        let [callee, bundle] = operands.as_slice() else {
            return Err(invalid());
        };
        let tuple = eval.p.node(*bundle);
        let literal = eval.p.node(proof.bundle.ok_or_else(invalid)?);
        let (ExprKind::Tuple(items), Type::Tuple(authored_types)) = (&literal.kind, &literal.ty)
        else {
            return Err(invalid());
        };
        let env = self.active.env;
        let Type::Tuple(types) = eval.type_at(&tuple.ty, env) else {
            return Err(invalid());
        };
        let signature = eval.type_at(&eval.p.node(*callee).ty, env);
        let output = eval.type_at(&source.ty, env);
        let width = values.len();
        if items.len() != width
            || !crate::hir::executable::bundle_instance(eval.p, &literal.ty, &tuple.ty)
            || !super::captura::checked_query_suffix_application(
                eval.p,
                proof,
                &callable,
                &signature,
                (&values, &types),
                &output,
            )
        {
            return Err(invalid());
        }
        if let V::Fun(function) = &mut callable {
            if proof.operation == CoreOp::QueryFilter
                && matches!(function.origin, CallableOrigin::NativeTemplate(_))
            {
                // This tuple owns the exact row witness. Keep other reads of
                // the original Filter reference stamped for their own sites.
                Rc::make_mut(function).origin = CallableOrigin::None;
            }
        }

        let mut mark = self.scopes.last().ok_or_else(invalid)?.mark;
        let mut residual = &signature;
        for (index, (value, actual)) in values.iter().zip(types).enumerate() {
            let Type::Fun(_, remaining) = residual else {
                return Err(invalid());
            };
            let last = index + 1 == width;
            let position = usize::from(proof.bound) + index;
            let callback =
                position == 0 || proof.operation == CoreOp::QueryAggregate && position == 1;
            let value =
                if proof.bundle != Some(*bundle)
                    && callback
                    && matches!(actual, Type::Fun(..))
                    && !equivalent_type(&eval.type_at(&authored_types[index], env), &actual)
                {
                    let V::Fun(fun) = value else {
                        return Err(invalid());
                    };
                    if fun.instance.as_ref().is_some_and(|earlier| {
                        !signature_instance_in(Some(eval.p), earlier, &actual)
                    }) {
                        return Err(invalid());
                    }
                    Eval::specialize_result(value.clone(), actual.clone())
                } else {
                    value.clone()
                };
            eval.record(Event::VmIndirectCall);
            let args = if last {
                CallArgs::unary(value)
            } else {
                eval.record(Event::UnaryValueBuffer);
                CallArgs::Owned(vec![value])
            };
            let result = if last { &output } else { remaining };
            let next = eval.prepare_apply(
                callable,
                args,
                Some(CallArgs::unary(actual)),
                Some(result.clone()),
                span,
                last.then_some(&mut mark),
            )?;
            callable = match (last && proof.saturated(), next) {
                (false, Evaluation::Value(value @ V::Fun(_))) => {
                    eval.record(Event::VmPartialCall);
                    value
                }
                (true, Evaluation::Value(value @ V::Query(_))) => value,
                _ => return Err(invalid()),
            };
            residual = remaining;
        }
        self.put(site.owner.dest, callable, span)
    }

    fn apply_query_limit_tuple(
        &mut self,
        eval: &mut Eval<'_>,
        site: Site,
        proof: EmptyQueryTupleLimit,
        values: resources::SharedValues<V>,
        callable: V,
    ) -> R<()> {
        let span = site.span;
        let invalid = || invariant(span, "empty tuple Limit lost its checked operands");
        let source = eval.p.node(site.source);
        let ExprKind::Call(Target::Builtin(CoreOp::ApplyTuple), operands) = &source.kind else {
            return Err(invalid());
        };
        let [callee, bundle] = operands.as_slice() else {
            return Err(invalid());
        };
        let tuple = eval.p.node(*bundle);
        let ExprKind::Tuple(items) = &tuple.kind else {
            return Err(invalid());
        };
        let [_, input] = items.as_slice() else {
            return Err(invalid());
        };
        if (*bundle, *input) != (proof.bundle, proof.input) {
            return Err(invalid());
        }
        let [count, plan @ V::Query(_)] = &values[..] else {
            return Err(invalid());
        };
        let env = self.active.env;
        let Type::Tuple(types) = eval.type_at(&tuple.ty, env) else {
            return Err(invalid());
        };
        let [count_type, plan_type] = types.try_into().map_err(|_| invalid())?;
        let signature = eval.type_at(&eval.p.node(*callee).ty, env);
        let Type::Fun(count_formal, residual) = &signature else {
            return Err(invalid());
        };
        let Type::Fun(expected_plan, expected_output) = residual.as_ref() else {
            return Err(invalid());
        };
        let output = eval.type_at(&source.ty, env);
        if count_type != Type::Prim(Prim::N)
            || count_formal.as_ref() != &count_type
            || !equivalent_type(expected_plan, &plan_type)
            || !equivalent_type(expected_plan, expected_output)
            || !equivalent_type(expected_output, &output)
        {
            return Err(invalid());
        }
        let reference = eval.p.arena.get(proof.reference.0).ok_or_else(invalid)?;
        let V::Fun(fun) = &callable else {
            return Err(invalid());
        };
        let Function::Core(CoreOp::QueryLimit, declared, schema) = &fun.code else {
            return Err(invalid());
        };
        if fun.bound.is_some()
            || !matches!(
                reference.kind,
                ExprKind::Reference(Target::Builtin(CoreOp::QueryLimit))
            )
            || reference.callee_type.is_some()
            || reference.lift_mode.is_some()
            || !signature_instance_in(Some(eval.p), &reference.ty, &signature)
        {
            return Err(invalid());
        }
        match fun.origin {
            CallableOrigin::NativeTemplate(origin)
                if origin == proof.reference
                    && *declared == reference.ty
                    && *schema == reference.table_schema
                    && fun.instance.as_ref().is_some_and(|actual| {
                        signature_instance_in(Some(eval.p), actual, &signature)
                    }) => {}
            CallableOrigin::None
                if signature.find_map(Type::variable_id).is_none()
                    && super::captura::checked_native_core_callable(
                        Some(eval.p),
                        &callable,
                        &signature,
                        span,
                    )? => {}
            _ => return Err(invalid()),
        }
        // Keep the ordinary unary buffer and checkpoint for the first stage
        // after the tuple and both of its operands have been evaluated.
        eval.record(Event::VmIndirectCall);
        eval.record(Event::UnaryValueBuffer);
        let Evaluation::Value(pending @ V::Fun(_)) = eval.prepare_apply(
            callable,
            CallArgs::Owned(vec![count.clone()]),
            Some(CallArgs::unary(count_type)),
            Some(residual.as_ref().clone()),
            span,
            None,
        )?
        else {
            return Err(invalid());
        };
        eval.record(Event::VmPartialCall);
        eval.record(Event::VmIndirectCall);
        let mut mark = self.scopes.last().ok_or_else(invalid)?.mark;
        let Evaluation::Value(result @ V::Query(_)) = eval.prepare_apply(
            pending,
            CallArgs::unary(plan.clone()),
            Some(CallArgs::unary(plan_type)),
            Some(output),
            span,
            Some(&mut mark),
        )?
        else {
            return Err(invalid());
        };
        self.put(site.owner.dest, result, span)
    }

    fn apply_fold_tuple(
        &mut self,
        eval: &mut Eval<'_>,
        site: Site,
        values: resources::SharedValues<V>,
        mut callable: V,
        (operation, prefix): (CoreOp, u8),
    ) -> R<()> {
        let span = site.span;
        let invalid = || {
            invariant(
                span,
                "tuple fold lost its verified producer or operand types",
            )
        };
        let source = eval.p.node(site.source);
        let ExprKind::Call(Target::Builtin(CoreOp::ApplyTuple), operands) = &source.kind else {
            return Err(invalid());
        };
        let [callee, tuple] = operands.as_slice() else {
            return Err(invalid());
        };
        let Type::Tuple(types) = eval.type_at(&eval.p.node(*tuple).ty, self.active.env) else {
            return Err(invalid());
        };
        let signature = eval.type_at(&eval.p.node(*callee).ty, self.active.env);
        let result = eval.type_at(&source.ty, self.active.env);
        let mut residual = &signature;
        let V::Fun(fun) = &callable else {
            return Err(invalid());
        };
        if !matches!(fun.code, Function::Core(actual, ..) if actual == operation)
            || fun.bound.as_ref().map_or(0, |bound| bound.values.len()) != usize::from(prefix)
            || types.len() != values.len()
        {
            return Err(invalid());
        }
        for (i, actual) in types.into_iter().enumerate() {
            let Type::Fun(input, output) = residual else {
                return Err(invalid());
            };
            if !equivalent_type(&actual, input) {
                return Err(invalid());
            }
            let final_stage = i + 1 == values.len();
            let operand = values[i].clone();
            if final_stage && usize::from(prefix) + values.len() == 3 {
                return self.apply_saturated_fold(
                    eval,
                    site.owner,
                    (callable, operand),
                    residual,
                    Some(values),
                    span,
                );
            }
            if !super::captura::checked_native_core_callable(
                Some(eval.p),
                &callable,
                residual,
                span,
            )? {
                return Err(invalid());
            }
            eval.record(Event::VmIndirectCall);
            let mut mark = eval.frames.len();
            let args = if final_stage {
                CallArgs::unary(operand)
            } else {
                eval.record(Event::UnaryValueBuffer);
                CallArgs::Owned(vec![operand])
            };
            let out = if final_stage { &result } else { output };
            let pending = eval.prepare_apply(
                callable,
                args,
                Some(CallArgs::unary(actual)),
                Some(out.clone()),
                span,
                final_stage.then_some(&mut mark),
            )?;
            let Evaluation::Value(value @ V::Fun(_)) = pending else {
                return Err(invalid());
            };
            eval.record(Event::VmPartialCall);
            callable = value;
            residual = output;
        }
        self.put(site.owner.dest, callable, span)
    }

    #[inline(never)]
    fn advance_tuple_application(
        &mut self,
        eval: &mut Eval<'_>,
        site: Site,
        mut bundle: Bundle,
        mut callable: V,
        packet: Option<Box<TupleReturn>>,
    ) -> R<()> {
        let span = site.span;
        let source = eval.p.node(site.source);
        let ExprKind::Call(Target::Builtin(crate::hir::CoreOp::ApplyTuple), operands) =
            &source.kind
        else {
            return Err(invariant(span, "invalid checked tuple application origin"));
        };
        let &[function, tuple] = operands.as_slice() else {
            return Err(invariant(
                span,
                "invalid checked tuple application operands",
            ));
        };
        let Type::Tuple(types) = &eval.p.node(tuple).ty else {
            return Err(invariant(span, "missing checked tuple operand types"));
        };
        let signature = &eval.p.node(function).ty;
        let compatible = if matches!(site.plan, TuplePlan::Saturating { .. }) {
            equivalent_type
        } else {
            Type::eq
        };
        let mut residual = result_type(signature, bundle.next);
        loop {
            let i = bundle.next;
            let (target, saturated) = site
                .plan
                .stage(i)
                .ok_or_else(|| invariant(span, "missing tuple application stage"))?;
            let final_stage = i + 1 == site.plan.width();
            let Type::Fun(input, output) = residual else {
                return Err(invariant(span, "missing checked tuple residual signature"));
            };
            let actual_input = types
                .get(i)
                .ok_or_else(|| invariant(span, "missing checked tuple operand type"))?;
            let V::Fun(f) = &callable else {
                return Err(invariant(span, "tuple stage residual is not callable"));
            };
            let Function::User { descriptor, .. } = &f.code else {
                return Err(invariant(span, "tuple stage has a foreign callable kind"));
            };
            let checked = eval.callable_descriptor(descriptor.body);
            if self.image.body(descriptor.body) != Some(target.function)
                || checked.is_none_or(|checked| !Rc::ptr_eq(&checked, descriptor))
                || usize::from(target.bound) != f.bound.as_ref().map_or(0, |args| args.values.len())
                || f.instance
                    .as_ref()
                    .is_some_and(|ty| !compatible(ty, residual))
                || usize::from(target.bound) + 1 > descriptor.formals.len()
                || saturated != (usize::from(target.bound) + 1 == descriptor.formals.len())
                || !compatible(actual_input, input)
            {
                return Err(invariant(
                    span,
                    "tuple stage owner, prefix or signature changed",
                ));
            }
            let shaped = saturated && descriptor.shape_contract.is_some();
            let returns_shape = shaped
                && descriptor
                    .shape_contract
                    .as_ref()
                    .is_some_and(|contract| contract.output.is_some());
            let arg = bundle.values[i].clone();
            self.preflight_inherited_callable(eval, target.function, &callable, span)?;
            bundle.next += 1;
            // Capture caller evidence before application can reuse its frame.
            // Tuple stages are closed, but their enclosing caller may carry
            // independent quantified parameters.
            let frame_free = if final_stage {
                if saturated {
                    self.prepare_return_instance(eval, site.at, target.function, span)?;
                }
                self.call_result_frame_free(eval, site.owner.dest)
            } else {
                eval.frame_free_at(output, self.active.env)
            };
            let mut mark = if final_stage {
                self.scopes
                    .last_mut()
                    .ok_or_else(|| invariant(span, "missing final tuple expression scope"))?
                    .mark
            } else {
                eval.frames.len()
            };
            eval.record(Event::VmIndirectCall);
            #[cfg(test)]
            if shaped {
                mensura::input_attempt(span);
            }
            let transfer = eval.prepare_apply(
                callable,
                CallArgs::unary(arg),
                Some(CallArgs::unary(actual_input.clone())),
                Some(if final_stage {
                    source.ty.clone()
                } else {
                    output.as_ref().clone()
                }),
                span,
                final_stage.then_some(&mut mark),
            )?;
            let (body, env, guarded, shape) = match transfer {
                Evaluation::Value(value @ V::Fun(_)) if !saturated => {
                    eval.record(Event::VmPartialCall);
                    if final_stage {
                        return self.put(site.owner.dest, value, span);
                    }
                    callable = value;
                    residual = output;
                    continue;
                }
                Evaluation::Next(body, env) | Evaluation::Guarded(body, env)
                    if saturated && !returns_shape =>
                {
                    let guarded = matches!(transfer, Evaluation::Guarded(..));
                    (body, env, guarded, None)
                }
                Evaluation::ShapeReturn(body, env, guard) if returns_shape => {
                    (body, env, false, Some(guard))
                }
                _ => return Err(invariant(span, "tuple application left its verified stage")),
            };
            if self.image.body(body) != Some(target.function) {
                return Err(invariant(span, "tuple stage resolves to another body"));
            }
            if shaped {
                eval.record(Event::VmShapeCall);
            }
            if final_stage {
                // The reference retains the fully evaluated tuple throughout
                // intermediate stages, but has no later element on the final
                // handoff. Release both tuple state and reusable scratch now.
                drop(bundle);
                drop(packet);
                return self.enter_checked_call(
                    eval,
                    target.function,
                    env,
                    site.at,
                    (mark, guarded, frame_free, shape),
                    span,
                );
            }
            let frame_free = frame_free || eval.frame_free_at(&eval.p.node(body).ty, env);
            let mut state = match packet {
                Some(state) => state,
                None => Box::new(TupleReturn {
                    site,
                    bundle: None,
                    awaiting: None,
                    _lease: resources::reserve_for::<TupleReturn>(1)
                        .map_err(|why| error(span, why))?,
                }),
            };
            let register_base = self.regs.len();
            let scope_base = self.scopes.len();
            let next = self
                .image
                .start(target.function, env, register_base, scope_base);
            state.bundle = Some(bundle);
            state.awaiting = Some(Awaiting {
                caller: std::mem::replace(&mut self.active, next),
                register_base,
                scope_base,
                mark,
                frame_free,
            });
            self.entering_mark = Some(eval.frames.len());
            self.returns.push_tuple_application(state, span)?;
            if let Some(guard) = shape {
                self.hold_shape_return(self.returns.depth(), guard)?;
            }
            return Ok(());
        }
    }

    #[inline(never)]
    pub(super) fn return_tuple_application(
        &mut self,
        eval: &mut Eval<'_>,
        mut packet: Box<TupleReturn>,
        value: V,
    ) -> R<()> {
        let site = packet.site;
        let awaiting = packet
            .awaiting
            .take()
            .filter(|lease| {
                lease.caller.function == site.owner.caller
                    && lease.caller.pc == site.owner.resume
                    && lease.register_base == self.active.base
                    && lease.scope_base == self.active.scopes_base
                    && !self.active_is_action()
            })
            .ok_or_else(|| invariant(site.span, "tuple stage has a foreign return owner"))?;
        let bundle = packet
            .bundle
            .take()
            .ok_or_else(|| invariant(site.span, "tuple stage lost its operand bundle"))?;
        if bundle.next == 0
            || bundle.next >= site.plan.width()
            || !site
                .plan
                .stage(bundle.next - 1)
                .is_some_and(|(_, saturated)| saturated)
        {
            return Err(invariant(
                site.span,
                "tuple return has the wrong stage stamp",
            ));
        }
        eval.finish_frame_scope(awaiting.mark, &value, |_| awaiting.frame_free);
        self.regs.truncate(self.active.base);
        self.active = awaiting.caller;
        self.advance_tuple_application(eval, site, bundle, value, Some(packet))
    }
}
