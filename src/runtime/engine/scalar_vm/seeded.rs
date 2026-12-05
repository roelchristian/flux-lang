//! Same-machine, ordered returns for a fully admitted strict sequence fold
//! or scan. The legacy HIR bridge is not a successor of this route.
use super::super::{
    call_args::CallArgs,
    continuatio::{Callback, SeededPrefix, Stage},
};
use super::*;
use crate::{
    hir::{
        executable::{SeededPath, SeededPlan, SeededTarget},
        SeededMode, SeededSite,
    },
    hir_eval::resources,
};

type Output = Option<SeededPrefix>;
type NativeStep = FoldStep<Output>;
type NativePending = PendingFold<Output>;

#[derive(Clone, Copy)]
struct Site {
    source: SeededSite,
    mode: SeededMode,
    path: SeededPath,
    dest: Reg,
    owner: FunctionId,
    resume: Pc,
    span: Span,
}

/// One boxed custody packet is reused at successive callback returns. It
/// occupies one slot of the ordinary return stack, not an alternate stack.
pub(super) struct SeededReturn {
    site: Site,
    caller: Option<Activation>,
    awaiting: Option<Awaiting>,
    _memory: resources::MemoryReservation,
}

struct Awaiting {
    token: NativePending,
    stamp: (Stage, usize),
    register_base: usize,
    scope_base: usize,
    mark: usize,
    env: usize,
    body: ExprId,
    frame_free: bool,
}

impl Machine<'_> {
    #[inline(never)]
    pub(super) fn start_seeded(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        plan: SeededPlan,
        args: CallArgs<V>,
        span: Span,
    ) -> R<()> {
        let owner = self.active.function;
        let (source, dest, resume) = self
            .image
            .code
            .seeded_return_site(owner, at, plan, ExecutionIr::from_prepared(eval.p))
            .ok_or_else(|| {
                invariant(
                    span,
                    "missing verified seeded caller, operand or finish owner",
                )
            })?;
        if self.active.pc != resume {
            return Err(invariant(
                span,
                "seeded continuation resume does not match the caller",
            ));
        }
        let Ok([reducer, seed, items]) = <[V; 3]>::try_from(args.into_vec()) else {
            return Err(invariant(
                span,
                "verified seeded reduction lacks three operands",
            ));
        };
        eval.tick(span)?;
        let ready = ReadyFold::seeded(plan.mode, reducer, seed, items, span)?;
        eval.record(Event::VmSeededSite);
        let step = ready.step(eval.frames.len());
        let path = if let (Some(alternate), FoldStep::Call(first)) = (plan.alternate, &step) {
            self.select_seeded_path(&first.callee, [plan.first, alternate], span)?
        } else {
            // An empty input never demands either callable. In particular,
            // it cannot enter the curried prefix just to select a path.
            plan.first
        };
        let site = Site {
            source,
            mode: plan.mode,
            path,
            dest,
            owner,
            resume,
            span,
        };
        self.advance_seeded(eval, site, step, None)
    }

    #[inline(never)]
    pub(super) fn return_seeded(
        &mut self,
        eval: &mut Eval<'_>,
        mut packet: Box<SeededReturn>,
        value: V,
        span: Span,
    ) -> R<()> {
        if self.active_is_action() {
            return Err(invariant(
                span,
                "action attempted to resume a seeded callback",
            ));
        }
        let site = packet.site;
        let caller = packet
            .caller
            .take()
            .filter(|caller| caller.function == site.owner && caller.pc == site.resume)
            .ok_or_else(|| invariant(span, "seeded callback has no matching caller lease"))?;
        let awaited = packet
            .awaiting
            .take()
            .ok_or_else(|| invariant(span, "missing seeded callback stage"))?;
        if awaited.stamp != awaited.token.stamp()
            || awaited.register_base != self.active.base
            || awaited.scope_base != self.active.scopes_base
        {
            return Err(invariant(
                span,
                "seeded callback returns to the wrong owner, element or phase",
            ));
        }
        let body_ty = &eval.p.node(awaited.body).ty;
        eval.finish_frame_scope(awaited.mark, &value, |eval| {
            awaited.frame_free || eval.frame_free_at(body_ty, awaited.env)
        });
        self.regs.truncate(self.active.base);
        self.active = caller;
        if site.mode == SeededMode::Fold {
            eval.record(Event::VmSeededFoldBodyReturn);
        }
        let next = self.accept_seeded(eval, site, awaited.token, value)?;
        self.advance_seeded(eval, site, next, Some(packet))
    }

    fn accept_seeded(
        &mut self,
        eval: &mut Eval<'_>,
        site: Site,
        token: NativePending,
        value: V,
    ) -> R<NativeStep> {
        let contract = site
            .source
            .contract(ExecutionIr::from_prepared(eval.p))
            .ok_or_else(|| invariant(site.span, "seeded callback contract changed"))?;
        eval.record(match token.stamp().0 {
            Stage::Prefix => Event::VmSeededPrefixReturn,
            Stage::Element => Event::VmSeededElementReturn,
        });
        Ok(match token.resume(Ok(value))? {
            Resumed::Call(callback) => FoldStep::Call(callback),
            Resumed::Element(element) => {
                let ready = element.finish(|mark, value| {
                    eval.finish_frame_scope(mark, value, |eval| {
                        eval.frame_free_at(contract.output, self.active.env)
                    });
                })?;
                ready.step(eval.frames.len())
            }
        })
    }

    fn advance_seeded(
        &mut self,
        eval: &mut Eval<'_>,
        site: Site,
        mut step: NativeStep,
        mut packet: Option<Box<SeededReturn>>,
    ) -> R<()> {
        let contract = site
            .source
            .contract(ExecutionIr::from_prepared(eval.p))
            .ok_or_else(|| invariant(site.span, "missing verified reducer stage types"))?;
        loop {
            let Callback {
                callee,
                argument,
                span,
                return_to,
            } = match step {
                FoldStep::Done(value) => {
                    self.put(site.dest, value, site.span)?;
                    eval.record(match site.mode {
                        SeededMode::Fold => Event::VmSeededFoldPublication,
                        SeededMode::Scan => Event::VmSeededScanPublication,
                    });
                    return Ok(());
                }
                FoldStep::Call(callback) => callback,
            };
            let stamp = return_to.stamp();
            let (target, signature) = match stamp.0 {
                Stage::Prefix => (site.path.prefix, contract.reducer),
                Stage::Element => (site.path.element, contract.residual),
            };
            let extends_prefix =
                self.checked_seeded_callee(eval, &callee, target, signature, span)?;
            let mark = eval.frames.len();
            let frame_free = Eval::application_frame_free(&callee, 1, None);
            #[cfg(test)]
            if target.shaped && !extends_prefix {
                mensura::input_attempt(span);
            }
            let prepared =
                eval.prepare_apply(callee, CallArgs::unary(argument), None, None, span, None)?;
            let (body, env, shape) = match prepared {
                Evaluation::Value(value @ V::Fun(_))
                    if extends_prefix && stamp.0 == Stage::Prefix =>
                {
                    eval.finish_frame_scope(mark, &value, |_| frame_free);
                    step = self.accept_seeded(eval, site, return_to, value)?;
                    continue;
                }
                Evaluation::Next(body, env) | Evaluation::Guarded(body, env)
                    if !extends_prefix && !target.returns_shape =>
                {
                    (body, env, None)
                }
                Evaluation::ShapeReturn(body, env, guard)
                    if !extends_prefix && target.returns_shape =>
                {
                    (body, env, Some(guard))
                }
                _ => {
                    return Err(invariant(
                        span,
                        "verified seeded application left its admitted phase",
                    ));
                }
            };
            if self.image.body(body) != Some(target.function) {
                return Err(invariant(
                    span,
                    "verified seed callback resolves to another body",
                ));
            }

            let mut packet = match packet.take() {
                Some(packet) => packet,
                None => Box::new(SeededReturn {
                    site,
                    caller: None,
                    awaiting: None,
                    _memory: resources::reserve_for::<SeededReturn>(1)
                        .map_err(|why| error(span, why))?,
                }),
            };
            let body_mark = eval.frames.len();
            let register_base = self.regs.len();
            let scope_base = self.scopes.len();
            let next = self
                .image
                .start(target.function, env, register_base, scope_base);
            packet.caller = Some(std::mem::replace(&mut self.active, next));
            packet.awaiting = Some(Awaiting {
                token: return_to,
                stamp,
                register_base,
                scope_base,
                mark,
                env,
                body,
                frame_free,
            });
            self.entering_mark = Some(body_mark);
            self.returns.push_seeded(packet, span)?;
            if let Some(guard) = shape {
                // This is a synchronous application from a native site:
                // retain its outer guard without charging tail-retained depth
                // inside the body. Any deeper guards drain before this one,
                // and all settle before callback acceptance.
                self.hold_shape_return(self.returns.depth(), guard)?;
            }
            if target.shaped {
                eval.record(Event::VmShapeCall);
            }
            eval.record(match stamp.0 {
                Stage::Prefix => Event::VmSeededPrefixEnter,
                Stage::Element => Event::VmSeededElementEnter,
            });
            return Ok(());
        }
    }

    fn select_seeded_path(&self, reducer: &V, paths: [SeededPath; 2], span: Span) -> R<SeededPath> {
        let V::Fun(fun) = reducer else {
            return Err(invariant(span, "verified reducer choice is not callable"));
        };
        let Function::User { descriptor, .. } = &fun.code else {
            return Err(invariant(
                span,
                "verified reducer choice has a foreign callable kind",
            ));
        };
        let owner = self.image.body(descriptor.body);
        let bound = fun.bound.as_ref().map_or(0, |bound| bound.values.len());
        paths
            .into_iter()
            .find(|path| {
                owner == Some(path.prefix.function) && bound == usize::from(path.prefix.bound)
            })
            .ok_or_else(|| invariant(span, "reducer is not one of the verified source producers"))
    }

    fn checked_seeded_callee(
        &self,
        eval: &Eval<'_>,
        callee: &V,
        target: SeededTarget,
        expected: &Type,
        span: Span,
    ) -> R<bool> {
        let V::Fun(fun) = callee else {
            return Err(invariant(span, "verified seeded reducer is not callable"));
        };
        let Function::User { descriptor, .. } = &fun.code else {
            return Err(invariant(
                span,
                "verified seeded reducer has a foreign callable kind",
            ));
        };
        let bound = fun.bound.as_ref().map_or(0, |bound| bound.values.len());
        let function = self
            .image
            .code
            .functions
            .get(target.function.0 as usize)
            .ok_or_else(|| invariant(span, "verified seeded target missing"))?;
        if self.image.body(descriptor.body) != Some(target.function)
            || bound != usize::from(target.bound)
            || usize::from(function.arity) != descriptor.formals.len()
            || bound >= descriptor.formals.len()
            || eval.callable_descriptor(descriptor.body).is_none()
            || descriptor.shape_contract.is_some() != target.shaped
            || descriptor
                .shape_contract
                .as_ref()
                .is_some_and(|shape| shape.output.is_some())
                != target.returns_shape
        {
            return Err(invariant(
                span,
                "verified seeded reducer body or bound prefix changed",
            ));
        }
        // An instance carries the remaining curried signature. Without
        // one, derive it from the declared signature and the exact prefix.
        let signature = if let Some(instance) = &fun.instance {
            instance
        } else {
            let mut declared = &descriptor.declared;
            for _ in 0..bound {
                let Type::Fun(_, residual) = declared else {
                    return Err(invariant(
                        span,
                        "verified reducer has an invalid curried prefix",
                    ));
                };
                declared = residual;
            }
            declared
        };
        if signature != expected {
            return Err(invariant(
                span,
                "verified reducer stage has a different signature",
            ));
        }
        Ok(bound + 1 < descriptor.formals.len())
    }
}

#[cfg(test)]
mod tests;
