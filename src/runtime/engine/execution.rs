//! Strict expression, block, pattern and suspended-action execution.
#[cfg(not(feature = "vm-only-qualification"))]
use super::{
    application::scalar_dyadic_prefix,
    array_builder,
    call_args::CallArgs,
    control::{succeeded, Control},
    evidence::{fun_arg, result_type, ContextualMethod},
    measure::Event,
    primitives::witnessed_op,
};
use super::{control::Failure, Eval, LexicalEnv};
use crate::{
    hir::{executable::Origin, ExprId, Literal, MatchArm, Pattern, RecoveryArm, Span},
    hir_eval::{
        decimal, domain, error, finite, invariant, parse_exact, resources, Action, Domain, Exact,
        R, V,
    },
    resolve::SymbolId,
    types::{Prim, Type},
};
#[cfg(not(feature = "vm-only-qualification"))]
use crate::{
    hir::{CoreOp, ExecutionIr, ExprKind, Step, Target},
    hir_eval::{as_bool, effects, function, native, numerical_plan, wide, Function},
};
use std::rc::Rc;

/// A tail position has no pending language operation. Result checks and
/// callable instantiation are folded in the driver, not pushed per call.
pub(super) enum Evaluation {
    Value(V),
    Next(ExprId, usize),
    /// The reference matcher selected this exact arm and installed its
    /// bindings. Only this edge can enter the independently verified body.
    SelectedArm {
        body: ExprId,
        env: usize,
        origin: Origin,
    },
    /// The next activation can carry recursively owned data or a newly
    /// escaping environment. Retain a checked bound until all heap-value
    /// destruction/formatting paths are themselves iterative.
    Guarded(ExprId, usize),
    /// A completed shape check is pending on the result, not on the host stack.
    ShapeReturn(ExprId, usize, Box<super::shape::ReturnShape>),
}

enum MatchBinding<'a> {
    Value(SymbolId, &'a V),
    Tail(SymbolId, Span, &'a resources::SharedValues<V>, usize),
}

impl Eval<'_> {
    /// The reference dispatcher is absent from VM-only qualification builds.
    /// Shared native helpers can still request a legacy bridge; that request
    /// stops here before interpreting an expression and remains a failed gate.
    #[cfg(feature = "vm-only-qualification")]
    pub(in crate::hir_eval) fn eval(&mut self, id: ExprId, _env: usize) -> R<V> {
        #[cfg(feature = "backend-audit")]
        let (refused, _trace_entry) = self
            .reference_audit
            .map(|audit| audit.enter_reference(|| (id, self.p.node(id))))
            .unwrap_or((false, None));
        #[cfg(feature = "backend-audit")]
        if refused {
            return Err(invariant(
                self.p.node(id).span,
                "strict backend audit refused reference evaluator re-entry within an admitted VM region",
            ));
        }
        Err(invariant(
            self.p.node(id).span,
            "recursive HIR evaluation is unavailable in the VM-only qualification build",
        ))
    }

    #[cfg(not(feature = "vm-only-qualification"))]
    pub(in crate::hir_eval) fn eval(&mut self, mut id: ExprId, mut env: usize) -> R<V> {
        #[cfg(feature = "backend-audit")]
        let (refused, _trace_entry) = self
            .reference_audit
            .map(|audit| audit.enter_reference(|| (id, self.p.node(id))))
            .unwrap_or((false, None));
        #[cfg(feature = "backend-audit")]
        if refused {
            return Err(invariant(
                self.p.node(id).span,
                "strict backend audit refused reference evaluator re-entry within an admitted VM region",
            ));
        }
        if self.backend == crate::ExecutionBackend::Vm {
            return Err(invariant(
                self.p.node(id).span,
                "VM backend refused reference evaluator entry",
            ));
        }
        #[cfg(test)]
        if super::scalar_vm::test_reference_entry_forbidden() {
            return Err(invariant(
                self.p.node(id).span,
                "strict VM region entered HIR evaluation",
            ));
        }
        if self.vm_startup_active {
            return Err(invariant(
                self.p.node(id).span,
                "reference evaluator entered during VM startup",
            ));
        }
        let p = self.p;
        let entry = (id, env);
        let entry_mark = self.frames.len();
        // The tail mark can be promoted to protect a local callee during
        // evaluation. It is not the ownership boundary on return.
        let mut mark = entry_mark;
        let mut retained = 0u16;
        let mut selected_arm = None;
        let mut outer_instance = None;
        let mut embedded_guard = None;
        let mut shape_returns = resources::TrackedVec::new();
        loop {
            let n = p.node(id);
            // The last (outermost) concrete function specialization wins when
            // returning. Resolve it before an activation is eligible to die.
            if outer_instance.is_none() && matches!(n.ty, Type::Fun(..) | Type::Var(_)) {
                let ty = self.type_at(&n.ty, env);
                if matches!(ty, Type::Fun(..)) {
                    outer_instance = Some(ty);
                }
            }
            // Repeating an exact-bit check on one immutable value cannot
            // change its answer. Preserve the innermost authored error span.
            if matches!(n.kind, ExprKind::Call(Target::Builtin(_), _)) {
                embedded_guard = Some(n.span);
            }
            let edge = selected_arm.take();
            let evaluated = if let Some((image, function)) = self
                .executable
                .and_then(|images| images.eligible_edge(self, id, env, edge))
            {
                #[cfg(feature = "backend-audit")]
                if let Some(trace) = self
                    .reference_audit
                    .and_then(super::audit::ReferenceAudit::trace)
                {
                    trace.delegate(image.trace_delegate(id, function));
                }
                super::scalar_vm::run(self, image, function, env, (mark, retained))
                    .map(Evaluation::Value)
            } else {
                self.with_expression(n.span, |eval| eval.eval_kind(id, env, &mut mark))
            };
            match evaluated? {
                Evaluation::Guarded(body, scope) => {
                    retained += 1;
                    if retained >= self.max_depth {
                        return Err(error(n.span, "tail call may retain a recursively nested value or environment beyond the configured depth limit"));
                    }
                    id = body;
                    env = scope;
                }
                Evaluation::Next(body, scope) => {
                    id = body;
                    env = scope;
                }
                Evaluation::SelectedArm {
                    body,
                    env: scope,
                    origin,
                } => {
                    selected_arm = Some(origin);
                    id = body;
                    env = scope;
                }
                Evaluation::ShapeReturn(body, scope, guard) => {
                    retained += 1;
                    if retained >= self.max_depth {
                        return Err(error(
                            guard.span,
                            "pending result shape checks exceed the configured depth limit",
                        ));
                    }
                    let span = guard.span;
                    shape_returns
                        .try_push(guard)
                        .map_err(|why| error(span, why))?;
                    id = body;
                    env = scope;
                }
                Evaluation::Value(v) => {
                    let mut v = wide::guard_value(v).map_err(|m| error(n.span, m))?;
                    if let Some(span) = embedded_guard {
                        v = wide::guard_embedded(v).map_err(|m| error(span, m))?;
                    }
                    while let Some(mut guard) = shape_returns.pop() {
                        #[cfg(feature = "backend-audit")]
                        let _phase = self.trace_phase(
                            super::ReferencePhase::ResultSettlement,
                            "expression.shape_return",
                            "shape_return",
                        );
                        self.check_shape_return(&mut guard, &v)?;
                    }
                    if let Some(instance) = outer_instance {
                        v = Self::specialize_result(v, instance);
                    }
                    #[cfg(feature = "backend-audit")]
                    let _phase = self.trace_phase(
                        super::ReferencePhase::Finalization,
                        "expression.release_frames",
                        "expression_return",
                    );
                    self.finish_frame_scope(entry_mark, &v, |eval| {
                        eval.frame_free_at(&p.node(entry.0).ty, entry.1)
                    });
                    return Ok(v);
                }
            }
        }
    }

    #[cfg(not(feature = "vm-only-qualification"))]
    fn eval_kind(&mut self, id: ExprId, env: usize, mark: &mut usize) -> R<Evaluation> {
        #[cfg(feature = "backend-audit")]
        if let Some(trace) = self
            .reference_audit
            .and_then(super::audit::ReferenceAudit::trace)
        {
            trace.dispatch(if !self.backend.requests_vm() {
                "reference_selected"
            } else if self.executable.is_none() {
                "no_executable_image"
            } else {
                "no_eligible_edge"
            });
        }
        if let Some(counters) = self.execution_metrics {
            counters.record(Event::HirDispatch);
            if self.backend.requests_vm() {
                counters.record(Event::HirFallbackDispatch);
            }
        }
        let p = self.p;
        let n = p.node(id);
        let s = n.span;
        match &n.kind {
            ExprKind::Call(Target::Builtin(CoreOp::TableFrom), args)
                if n.table_schema.is_none()
                    && matches!(
                        &p.node(args[0]).kind,
                        ExprKind::Call(Target::Builtin(CoreOp::Rows), _)
                    ) =>
            {
                // The direct round trip preserves its actual input layout.
                // Two arguments can share an open row type while differing
                // in column order; the other argument is not its witness.
                let ExprKind::Call(_, source) = &p.node(args[0]).kind else {
                    unreachable!("checked row round trip")
                };
                match self.eval(source[0], env)? {
                    table @ V::Table(_) => Ok(Evaluation::Value(table)),
                    _ => Err(invariant(s, "checked row round trip needs a table")),
                }
            }
            ExprKind::Call(Target::Builtin(CoreOp::Default), args) => {
                let [fallback, stored] = args.as_slice() else {
                    return Err(error(s, "invalid fallback operands"));
                };
                match self.eval(*stored, env)? {
                    V::Optional(Some(v)) => Ok(Evaluation::Value(v.as_ref().clone())),
                    V::Optional(None) => Ok(Evaluation::Next(*fallback, env)),
                    _ => Err(error(s, "fallback requires an optional second operand")),
                }
            }
            ExprKind::Call(target, ids) => {
                if matches!(target, Target::Builtin(CoreOp::SortAsc | CoreOp::SortDesc)) {
                    if let Some(result) = super::projected_sort::try_chain(self, id, env) {
                        return result.map(Evaluation::Value);
                    }
                }
                if matches!(target, Target::Builtin(CoreOp::ArrayForm)) {
                    if let Some(result) = array_builder::try_form_range(self, id, env, ids) {
                        return result.map(Evaluation::Value);
                    }
                }
                if n.ty.array_element().is_some() {
                    if let Target::Builtin(op) = target {
                        // Root entry was already charged. Replay suppresses
                        // only speculation over ready inputs, not staged regions.
                        use numerical_plan::Attempt;
                        match numerical_plan::try_eval(self, *op, id, env, !self.suppress_dag) {
                            Attempt::Done(result) => return result.map(Evaluation::Value),
                            Attempt::Replay => {
                                self.suppress_dag = true;
                                let replay = self.eval_kind(id, env, mark);
                                self.suppress_dag = false;
                                return replay;
                            }
                            Attempt::Miss => {}
                        }
                    }
                }
                if matches!(
                    &n.evidence,
                    Some(crate::core::operation::Operation::ScalarLift)
                ) {
                    return self.eval_scalar_lift(id, env, target, ids);
                }
                if let Target::Builtin(op) = target {
                    if !matches!(op, CoreOp::Apply | CoreOp::ApplyTuple) {
                        return self.eval_native_call(id, env);
                    }
                }
                self.eval_application_call(id, env, target, ids, mark)
            }
            _ => self.eval_noncall(id, env),
        }
    }

    /// Keep ordinary native recursive bridges on the owned-vector protocol.
    /// The inline packet only serves routes which consume it, and must not
    /// enlarge every recursively reentered native evaluator activation.
    #[inline(never)]
    #[cfg(not(feature = "vm-only-qualification"))]
    fn eval_native_call(&mut self, origin: ExprId, env: usize) -> R<Evaluation> {
        let call = ExecutionIr::from_prepared(self.p)
            .kernel_call(origin)
            .ok_or_else(|| invariant(self.p.node(origin).span, "invalid native dispatch origin"))?;
        let ids = call.operands();
        if !ids.is_empty() {
            self.record(Event::DirectValueBuffer);
        }
        let values = self.eval_owned_operands(ids, env)?;
        self.invoke_kernel_call(origin, &call, env, values)
            .map(Evaluation::Value)
    }

    /// A scalar lift also reenters through a native scheduler. Build the
    /// outer collection sources once, in this thin dispatch path, and keep
    /// only the small per-cell operands inline.
    #[inline(never)]
    #[cfg(not(feature = "vm-only-qualification"))]
    fn eval_scalar_lift(
        &mut self,
        id: ExprId,
        env: usize,
        target: &Target,
        ids: &[ExprId],
    ) -> R<Evaluation> {
        let n = self.p.node(id);
        let s = n.span;
        let f = match target {
            Target::Symbol(sid) => Some(self.load_at(env, id, *sid, s)?),
            Target::Builtin(_) => None,
            _ => return Err(invariant(s, "invalid checked scalar lift target")),
        };
        if !ids.is_empty() {
            self.record(Event::DirectValueBuffer);
        }
        let args = self.eval_owned_operands(ids, env)?;
        let output = self.type_at(&n.ty, env);
        let sources = ids
            .iter()
            .map(|id| self.type_at(&self.p.node(*id).ty, env))
            .collect::<Vec<_>>();
        let callable = if let Target::Symbol(_) = target {
            let signature = n
                .callee_type
                .as_ref()
                .ok_or_else(|| invariant(s, "missing checked scalar callable signature"))?;
            Some(self.specialize_fun(f.expect("callee loaded"), signature, env))
        } else {
            None
        };
        crate::hir_eval::array::aligned::scalar(
            (&args, &sources),
            &output,
            self,
            s,
            callable.is_none(),
            |eval, cells, item| match (target, &callable) {
                (Target::Symbol(_), Some(f)) => {
                    eval.apply_args(f.clone(), cells, None, Some(item.clone()), s)
                }
                (Target::Builtin(op), _) => eval.core(*op, cells.into_vec(), item, None, None, s),
                _ => Err(invariant(s, "invalid checked scalar lift target")),
            },
        )
        .map(Evaluation::Value)
    }

    #[inline(never)]
    #[cfg(not(feature = "vm-only-qualification"))]
    fn eval_owned_operands(&mut self, ids: &[ExprId], env: usize) -> R<Vec<V>> {
        #[cfg(feature = "backend-audit")]
        let _phase = self.trace_phase(
            super::ReferencePhase::OperandPreparation,
            "expression.owned_operands",
            "application",
        );
        let mut values = Vec::with_capacity(ids.len());
        for &operand in ids {
            values.push(self.eval(operand, env)?);
        }
        Ok(values)
    }

    #[inline(never)]
    #[cfg(not(feature = "vm-only-qualification"))]
    fn eval_application_call(
        &mut self,
        id: ExprId,
        env: usize,
        target: &Target,
        ids: &[ExprId],
        mark: &mut usize,
    ) -> R<Evaluation> {
        let s = self.p.node(id).span;
        let f = match target {
            Target::Symbol(sid) => Some(self.load_at(env, id, *sid, s)?),
            Target::Builtin(_)
            | Target::Contextual(..)
            | Target::OrderedContext(..)
            | Target::NominalContext(..)
            | Target::Projection(_)
            | Target::Constructor(_) => None,
        };
        let args = {
            #[cfg(feature = "backend-audit")]
            let _phase = self.trace_phase(
                super::ReferencePhase::OperandPreparation,
                "expression.call_operands",
                "application",
            );
            if ids.len() <= 2
                && matches!(
                    target,
                    Target::Symbol(_)
                        | Target::NominalContext(..)
                        | Target::Builtin(CoreOp::Apply | CoreOp::ApplyTuple)
                )
            {
                CallArgs::try_from_exact(ids.iter().map(|&operand| self.eval(operand, env)))?
            } else {
                if !ids.is_empty() {
                    self.record(Event::DirectValueBuffer);
                }
                CallArgs::Owned(self.eval_owned_operands(ids, env)?)
            }
        };
        self.dispatch_call(id, env, f, args, mark)
    }

    #[cfg(not(feature = "vm-only-qualification"))]
    fn dispatch_call(
        &mut self,
        id: ExprId,
        env: usize,
        f: Option<V>,
        args: CallArgs<V>,
        mark: &mut usize,
    ) -> R<Evaluation> {
        let p = self.p;
        let n = p.node(id);
        let s = n.span;
        let ExprKind::Call(target, ids) = &n.kind else {
            return Err(invariant(s, "missing checked call target"));
        };
        let arg_types = |eval: &Self| {
            CallArgs::from_exact(ids.iter().map(|id| eval.type_at(&p.node(*id).ty, env)))
        };
        Ok(Evaluation::Value(match target {
            Target::Builtin(CoreOp::Apply | CoreOp::ApplyTuple) => {
                let [f, arg] = match args {
                    CallArgs::Binary(values) => values,
                    _ => return Err(error(s, "invalid typed application")),
                };
                let input = self.type_at(&p.node(ids[1]).ty, env);
                let output = self.type_at(&n.ty, env);
                if matches!(target, Target::Builtin(CoreOp::ApplyTuple)) {
                    let (V::Tuple(v), Type::Tuple(types)) = (arg, input) else {
                        return Err(error(s, "@@ expects a checked tuple bundle"));
                    };
                    let sig = self.type_at(&p.node(ids[0]).ty, env);
                    if let ([first, second], [a, b]) = (&v[..], types.as_slice()) {
                        // As in callback application, only a proven inert
                        // prefix may be elided. Keep both application ticks
                        // and the second stage's tail/shape return policy.
                        if scalar_dyadic_prefix(&f, a, b, &output)
                            && fun_arg(&sig, 0) == Some(a)
                            && fun_arg(&sig, 1) == Some(b)
                            && result_type(&sig, 2) == &output
                        {
                            let first = first.clone();
                            self.elide_scalar_prefix(s)?;
                            return self.prepare_apply(
                                f,
                                CallArgs::Binary([first, second.clone()]),
                                Some(CallArgs::Binary([a.clone(), b.clone()])),
                                Some(output),
                                s,
                                Some(mark),
                            );
                        }
                    }
                    let mut f = f;
                    for (i, (operand, actual)) in v.iter().zip(types).enumerate() {
                        let next = result_type(&sig, i + 1);
                        let result = if i + 1 == v.len() {
                            output.clone()
                        } else {
                            next.clone()
                        };
                        if i + 1 == v.len() {
                            return self.prepare_apply(
                                f,
                                CallArgs::unary(operand.clone()),
                                Some(CallArgs::unary(actual)),
                                Some(result),
                                s,
                                Some(mark),
                            );
                        }
                        f = self.apply_unary(f, operand.clone(), actual, result, s)?;
                    }
                    f
                } else {
                    return self.prepare_apply(
                        f,
                        CallArgs::unary(arg),
                        Some(CallArgs::unary(input)),
                        Some(output),
                        s,
                        Some(mark),
                    );
                }
            }
            Target::Builtin(_) => return Err(invariant(s, "invalid application dispatch target")),
            Target::Contextual(op, head) => {
                let method = self.contextual_method(*op, *head, env).ok_or_else(|| {
                    invariant(s, "missing admitted contextual constructor witness")
                })?;
                let op = match method {
                    ContextualMethod::Native(op) => op,
                    ContextualMethod::Ordered(owner) => {
                        let output = self.type_for_dispatch(&n.ty, env);
                        return self
                            .ordered_context(
                                *op,
                                &owner,
                                args.into_vec(),
                                &arg_types(self),
                                &output,
                                s,
                            )
                            .map(Evaluation::Value);
                    }
                    ContextualMethod::Source(method) => {
                        let output = self.type_at(&n.ty, env);
                        let callable = self.load(0, method, s)?;
                        let input = arg_types(self);
                        return self.prepare_apply(
                            callable,
                            args,
                            Some(input),
                            Some(output),
                            s,
                            Some(mark),
                        );
                    }
                };
                let output = self.type_for_dispatch(&n.ty, env);
                if let Some(op) = witnessed_op(op) {
                    self.witnessed_core(op, args.into_vec(), &arg_types(self), &output, None, s)?
                } else {
                    self.core(op, args.into_vec(), &output, None, None, s)?
                }
            }
            Target::OrderedContext(op, owner) => {
                let output = self.type_for_dispatch(&n.ty, env);
                self.ordered_context(*op, owner, args.into_vec(), &arg_types(self), &output, s)?
            }
            Target::NominalContext(_, method) => {
                let callable = self.load(0, *method, s)?;
                let input = arg_types(self);
                let output = self.type_at(&n.ty, env);
                return self.prepare_apply(
                    callable,
                    args,
                    Some(input),
                    Some(output),
                    s,
                    Some(mark),
                );
            }
            Target::Constructor(id) => self.make_variant(*id, args.into_vec(), s)?,
            Target::Projection(field) => {
                let [v]: [V; 1] = args
                    .into_vec()
                    .try_into()
                    .map_err(|_| error(s, "invalid projection operand count"))?;
                crate::hir_eval::value::projection_at(field, self.p.record_slot(id), v, s)?
            }
            Target::Symbol(_) => {
                let mut f = f.expect("callee loaded");
                if let Some(sig) = n.callee_type.as_ref() {
                    if matches!(&f, V::Fun(f)
                        if f.bound.is_none() && matches!(&f.code,
                            Function::User { descriptor, .. }
                            if descriptor.formals.len() == args.len()
                                && matches!(descriptor.evidence, crate::hir::EvidencePlan::Closed)))
                    {
                        return self.prepare_apply(f, args, None, None, s, Some(mark));
                    }
                    f = self.specialize_fun(f, sig, env);
                    if !matches!(&f, V::Fun(f) if matches!(&f.code, Function::User { descriptor, .. } if descriptor.open_rows))
                    {
                        return self.prepare_apply(f, args, None, None, s, Some(mark));
                    }
                }
                let input = arg_types(self);
                let output = self.type_at(&n.ty, env);
                return self.prepare_apply(f, args, Some(input), Some(output), s, Some(mark));
            }
        }))
    }

    pub(super) fn eval_literal(&self, v: &Literal, checked: &Type, env: usize, s: Span) -> R<V> {
        let convert = |message| error(s, message);
        Ok(match v {
            Literal::Integer(i) => {
                let ty = self.type_at(checked, env);
                if ty == Type::Prim(Prim::R) {
                    finite(*i as f64).map_err(convert)?
                } else {
                    let d = domain(&ty)
                        .ok_or_else(|| error(s, "integer literal has no checked numeric domain"))?;
                    if d == Domain::Decimal {
                        decimal::decimal_literal(&i.to_string()).map_err(convert)?
                    } else {
                        V::Exact(Exact::integer(*i, d).as_domain(d).map_err(convert)?)
                    }
                }
            }
            Literal::Numeric(text) => {
                let ty = self.type_at(checked, env);
                if text.ends_with('r') || ty == Type::Prim(Prim::R) {
                    let raw = text.strip_suffix('r').unwrap_or(text);
                    finite(raw.parse().map_err(|_| error(s, "invalid real literal"))?)
                        .map_err(convert)?
                } else {
                    parse_exact(text, &ty).map_err(convert)?
                }
            }
            Literal::Bool(b) => V::Bool(*b),
            Literal::String(text) => crate::hir_eval::value::Text::copy(text)
                .map(V::String)
                .map_err(|why| error(s, why))?,
            Literal::Char(c) => V::Char(*c),
            Literal::Unit => V::Unit,
        })
    }

    #[cfg(not(feature = "vm-only-qualification"))]
    fn eval_noncall(&mut self, id: ExprId, env: usize) -> R<Evaluation> {
        let p = self.p;
        let n = p.node(id);
        let s = n.span;
        let convert = |message| error(s, message);
        Ok(Evaluation::Value(match &n.kind {
            ExprKind::Literal(v) => self.eval_literal(v, &n.ty, env, s)?,
            ExprKind::Load(sid) => self.load_at(env, id, *sid, s)?,
            ExprKind::Reference(Target::Symbol(sid)) => {
                self.snapshot_named_reference(self.load_at(env, id, *sid, s)?)
            }
            ExprKind::Reference(Target::Constructor(id)) => {
                let arity = p
                    .constructors
                    .get(id)
                    .ok_or_else(|| invariant(s, "checked constructor is absent"))?
                    .payload
                    .len();
                if arity == 0 {
                    self.make_variant(*id, Vec::new(), s)?
                } else {
                    function(Function::Constructor(*id, arity))
                }
            }
            ExprKind::Reference(Target::Projection(field)) => {
                function(Function::Projection(field.clone(), p.record_slot(id)))
            }
            ExprKind::Reference(Target::Builtin(op)) => function(Function::Core(
                *op,
                self.type_at(&n.ty, env),
                n.table_schema.clone(),
            )),
            ExprKind::Reference(Target::OrderedContext(op, _)) => {
                function(Function::Core(*op, self.type_at(&n.ty, env), None))
            }
            ExprKind::Reference(Target::Contextual(op, head)) => {
                let method = self.contextual_method(*op, *head, env).ok_or_else(|| {
                    invariant(s, "missing admitted contextual constructor witness")
                })?;
                match method {
                    ContextualMethod::Native(op) => {
                        function(Function::Core(op, self.type_at(&n.ty, env), None))
                    }
                    ContextualMethod::Ordered(_) => {
                        function(Function::Core(*op, self.type_at(&n.ty, env), None))
                    }
                    ContextualMethod::Source(method) => {
                        let callable = self.load(0, method, s)?;
                        self.specialize_fun(callable, &n.ty, env)
                    }
                }
            }
            ExprKind::Reference(Target::NominalContext(_, method)) => {
                let callable = self.load(0, *method, s)?;
                self.specialize_fun(callable, &n.ty, env)
            }
            ExprKind::Call(..) => {
                return Err(invariant(s, "checked call bypassed argument evaluation"))
            }
            ExprKind::Tuple(ids) | ExprKind::Sequence(ids) => {
                if matches!(n.kind, ExprKind::Sequence(_))
                    && ids.len() > resources::limits().max_elements
                {
                    return Err(error(s, "sequence exceeds the collection limit"));
                }
                let xs = resources::SharedValues::try_collect(
                    ids.len(),
                    s,
                    ids.iter().map(|id| self.eval(*id, env)),
                )?;
                if matches!(n.kind, ExprKind::Tuple(_)) {
                    V::Tuple(xs)
                } else {
                    V::Sequence(xs)
                }
            }
            ExprKind::Dictionary(entries) => self.dictionary(entries, env, s)?,
            ExprKind::Record(fields) => V::Record(crate::hir_eval::value::Record::pack_at(
                fields.len(),
                fields.iter().map(|(name, _)| name.as_ref()),
                s,
                fields.iter().map(|(_, value)| self.eval(*value, env)),
            )?),
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                for &(a, b) in branches {
                    if as_bool(&self.eval(a, env)?).map_err(convert)? {
                        return Ok(Evaluation::Next(b, env));
                    }
                }
                return Ok(Evaluation::Next(*otherwise, env));
            }
            ExprKind::Closure { body, .. } => {
                self.user_function(*body, self.capture_environment(id, env), s)?
            }
            ExprKind::Pipeline(stages) => {
                let mut value = V::Unit;
                for (i, stage) in stages.iter().enumerate() {
                    let scope = if let Some(input) = stage.input {
                        let scope = self.frame(env, self.entry_layout(stage.expr, s)?, s)?;
                        self.put(scope, input, value, s)?;
                        scope
                    } else {
                        env
                    };
                    if i + 1 == stages.len() {
                        return Ok(Evaluation::Next(stage.expr, scope));
                    }
                    value = self.eval(stage.expr, scope)?;
                }
                value
            }
            ExprKind::Fallible {
                boundary,
                steps,
                tail,
            } => match self.block(id, steps, *tail, env, s) {
                Ok(v) => succeeded(v),
                Err(Control::Raise {
                    boundary: target,
                    failure,
                }) if target == *boundary => V::Outcome(Err(failure)),
                Err(other) => return Err(other),
            },
            ExprKind::Raise { boundary, payload } => {
                let v = {
                    #[cfg(feature = "backend-audit")]
                    let _phase = self.trace_phase(
                        super::ReferencePhase::ResultSettlement,
                        "expression.raise_payload",
                        "raise",
                    );
                    self.eval(*payload, env)?
                };
                return Err(Control::Raise {
                    boundary: *boundary,
                    failure: Failure::new(Rc::new(v), s, None),
                });
            }
            ExprKind::Propagate { boundary, result } => {
                let result = {
                    #[cfg(feature = "backend-audit")]
                    let _phase = self.trace_phase(
                        super::ReferencePhase::ResultSettlement,
                        "expression.propagate_operand",
                        "propagation",
                    );
                    self.eval(*result, env)?
                };
                match result {
                    V::Outcome(Ok(v)) => v.as_ref().clone(),
                    V::Outcome(Err(mut f)) => {
                        Rc::make_mut(&mut f).propagations.push(s);
                        return Err(Control::Raise {
                            boundary: *boundary,
                            failure: f,
                        });
                    }
                    _ => return Err(invariant(s, "checked propagation operand was not Result")),
                }
            }
            ExprKind::Match { value, arms } => {
                let value = self.eval(*value, env)?;
                for (index, arm) in arms.iter().enumerate() {
                    if let Some(local) = self.select_match(arm, &value, env, s)? {
                        if self.executable.is_some() {
                            if let Ok(index) = u32::try_from(index) {
                                return Ok(Evaluation::SelectedArm {
                                    body: arm.body,
                                    env: local,
                                    origin: Origin::MatchArm {
                                        scope: id,
                                        arm: index,
                                    },
                                });
                            }
                        }
                        return Ok(Evaluation::Next(arm.body, local));
                    }
                }
                return Err(invariant(s, "checked match did not cover the scrutinee"));
            }
            ExprKind::Recover { result, arms } => {
                let result = {
                    #[cfg(feature = "backend-audit")]
                    let _phase = self.trace_phase(
                        super::ReferencePhase::ResultSettlement,
                        "expression.recover_operand",
                        "recovery",
                    );
                    self.eval(*result, env)?
                };
                match result {
                    V::Outcome(Ok(v)) => v.as_ref().clone(),
                    V::Outcome(Err(f)) => {
                        for (index, arm) in arms.iter().enumerate() {
                            let Some(local) = self.select_recovery(arm, &f, env, s)? else {
                                continue;
                            };
                            if self.executable.is_some() {
                                if let Ok(index) = u32::try_from(index) {
                                    return Ok(Evaluation::SelectedArm {
                                        body: arm.body,
                                        env: local,
                                        origin: Origin::RecoveryArm {
                                            scope: id,
                                            arm: index,
                                        },
                                    });
                                }
                            }
                            return Ok(Evaluation::Next(arm.body, local));
                        }
                        return Err(invariant(
                            s,
                            "checked recovery did not cover the failure variant",
                        ));
                    }
                    _ => return Err(invariant(s, "checked recovery operand was not Result")),
                }
            }
            ExprKind::Block {
                suspended: true, ..
            } => V::Action(Rc::new(Action::Block {
                expr: id,
                env: self.capture_environment(id, env),
            })),
            ExprKind::Block { steps, tail, .. } => {
                return self.prepare_block(id, steps, *tail, LexicalEnv::Linked(env), s);
            }
        }))
    }
    /// Select and install exactly one authored match arm. The scheduler
    /// owns choosing whether to request the next arm and executing its body.
    pub(super) fn select_match(
        &mut self,
        arm: &MatchArm,
        value: &V,
        env: usize,
        span: Span,
    ) -> R<Option<usize>> {
        let Some(bindings) = self.match_value(&arm.pattern, value)? else {
            return Ok(None);
        };
        let local = self.frame(env, self.entry_layout(arm.body, span)?, span)?;
        for binding in bindings {
            let (id, value) = match binding {
                MatchBinding::Value(id, value) => (id, value.clone()),
                MatchBinding::Tail(id, span, values, skip) => {
                    (id, self.bind_match_tail(values, skip, span)?)
                }
            };
            self.put(local, id, value, arm.pattern.span)?;
        }
        Ok(Some(local))
    }

    pub(super) fn select_recovery(
        &mut self,
        arm: &RecoveryArm,
        failure: &Failure,
        env: usize,
        span: Span,
    ) -> R<Option<usize>> {
        let bindings = match &arm.pattern {
            Pattern::Wildcard => Vec::new(),
            Pattern::Bind(id) => vec![(*id, failure.payload.as_ref().clone())],
            Pattern::Constructor { id, fields } => {
                let V::Variant(variant) = failure.payload.as_ref() else {
                    return Ok(None);
                };
                if variant.constructor != *id {
                    return Ok(None);
                }
                if fields.len() != variant.fields.len() {
                    return Err(invariant(
                        arm.span,
                        "checked recovery pattern arity differs",
                    ));
                }
                fields
                    .iter()
                    .zip(variant.fields.iter())
                    .filter_map(|(id, value)| id.map(|id| (id, value.clone())))
                    .collect()
            }
        };
        let local = self.frame(env, self.entry_layout(arm.body, span)?, span)?;
        for (id, value) in bindings {
            self.put(local, id, value, arm.span)?;
        }
        Ok(Some(local))
    }

    fn match_value<'v>(
        &mut self,
        pattern: &crate::hir::ValuePattern,
        value: &'v V,
    ) -> R<Option<Vec<MatchBinding<'v>>>> {
        use crate::hir::{ValuePattern, ValuePatternKind as P};
        enum Work<'p, 'v> {
            Pattern(&'p ValuePattern, &'v V),
            Tail(&'p ValuePattern, &'v resources::SharedValues<V>, usize),
        }
        let mut bindings = Vec::new();
        let mut stack = vec![Work::Pattern(pattern, value)];
        while let Some(job) = stack.pop() {
            let (pattern, value) = match job {
                Work::Pattern(pattern, value) => (pattern, value),
                Work::Tail(pattern, values, skip) => {
                    self.tick(pattern.span)?;
                    match pattern.kind {
                        P::Bind(id) => {
                            bindings.push(MatchBinding::Tail(id, pattern.span, values, skip));
                        }
                        P::Wildcard => {}
                        _ => return Err(invariant(pattern.span, "invalid checked sequence rest")),
                    }
                    continue;
                }
            };
            self.tick(pattern.span)?;
            let descend = |(pattern, value)| Work::Pattern(pattern, value);
            match (&pattern.kind, value) {
                (P::Wildcard, _) => {}
                (P::Bind(id), value) => bindings.push(MatchBinding::Value(*id, value)),
                (P::Constructor(id, fields), V::Variant(actual))
                    if *id == actual.constructor && fields.len() == actual.fields.len() =>
                {
                    stack.extend(fields.iter().zip(actual.fields.iter()).rev().map(descend));
                }
                (P::Tuple(parts), V::Tuple(values)) if parts.len() == values.len() => {
                    stack.extend(parts.iter().zip(values.iter()).rev().map(descend));
                }
                (P::Sequence { prefix, rest }, V::Sequence(values))
                    if prefix.len() <= values.len()
                        && (rest.is_some() || prefix.len() == values.len()) =>
                {
                    if let Some(rest) = rest {
                        stack.push(Work::Tail(rest, values, prefix.len()));
                    }
                    stack.extend(prefix.iter().zip(values.iter()).rev().map(descend));
                }
                (P::Record(parts), V::Record(values)) => {
                    for (name, part) in parts.iter().rev() {
                        let Some((_, value)) = values.iter().find(|(key, _)| *key == name.as_ref())
                        else {
                            return Ok(None);
                        };
                        stack.push(Work::Pattern(part, value));
                    }
                }
                (P::Optional(Some(part)), V::Optional(Some(value))) => {
                    stack.push(Work::Pattern(part, value));
                }
                (P::Optional(None), V::Optional(None)) | (P::Unit, V::Unit) => {}
                (P::Bool(expected), V::Bool(actual)) if expected == actual => {}
                _ => return Ok(None),
            }
        }
        Ok(Some(bindings))
    }
    fn bind_match_tail(
        &mut self,
        values: &resources::SharedValues<V>,
        skip: usize,
        span: Span,
    ) -> R<V> {
        let tail = &values[skip..];
        self.charge_work(tail.len(), span)?;
        // Controlled runs use the reference path and retain its checkpoints.
        if resources::optimized() {
            let view = values.suffix_view(skip, |value| {
                matches!(
                    value,
                    V::Exact(_) | V::Real(_) | V::Complex(_) | V::Bool(_) | V::Char(_) | V::Unit
                )
            });
            if let Some(view) = view {
                return Ok(V::Sequence(view));
            }
        }
        if !self.controlled {
            return resources::SharedValues::try_clone_slice(tail, span).map(V::Sequence);
        }
        let inputs = tail.iter().enumerate().map(|(i, item)| {
            if i != 0 && i % 1_024 == 0 {
                crate::hir_eval::cancellation::checkpoint(span)?;
            }
            Ok(item.clone())
        });
        resources::SharedValues::try_collect(tail.len(), span, inputs).map(V::Sequence)
    }
    #[cfg(not(feature = "vm-only-qualification"))]
    fn block(
        &mut self,
        expr: ExprId,
        steps: &[Step],
        tail: Option<ExprId>,
        parent: usize,
        span: Span,
    ) -> R<V> {
        self.block_in(expr, steps, tail, LexicalEnv::Linked(parent), span)
    }

    #[cfg(not(feature = "vm-only-qualification"))]
    fn block_in(
        &mut self,
        expr: ExprId,
        steps: &[Step],
        tail: Option<ExprId>,
        parent: LexicalEnv,
        span: Span,
    ) -> R<V> {
        let mark = self.frames.len();
        let (value, body_type) = match self.prepare_block(expr, steps, tail, parent, span)? {
            Evaluation::Value(value) => (value, None),
            Evaluation::Next(body, scope) | Evaluation::Guarded(body, scope) => {
                #[cfg(feature = "backend-audit")]
                let _phase = self.trace_phase(
                    super::ReferencePhase::Expression,
                    "block.tail",
                    "block_return",
                );
                (self.eval(body, scope)?, Some((body, scope)))
            }
            Evaluation::ShapeReturn(..) | Evaluation::SelectedArm { .. } => {
                unreachable!("block preparation only yields a body or value")
            }
        };
        self.finish_frame_scope(mark, &value, |eval| {
            body_type.is_none_or(|(body, env)| eval.frame_free_at(&eval.p.node(body).ty, env))
        });
        Ok(value)
    }

    #[cfg(not(feature = "vm-only-qualification"))]
    fn prepare_block(
        &mut self,
        expr: ExprId,
        steps: &[Step],
        tail: Option<ExprId>,
        parent: LexicalEnv,
        span: Span,
    ) -> R<Evaluation> {
        let env = self.block_frame(expr, parent, span)?;
        for step in steps {
            if let Step::Define(d) = step {
                if !d.formals.is_empty() {
                    self.define_fun(d, env)?;
                }
            }
        }
        for step in steps {
            match step {
                Step::Define(d) if d.formals.is_empty() => {
                    self.prepare_binding(env, d.symbol, d.span)?;
                    #[cfg(feature = "backend-audit")]
                    let _phase = self.trace_phase(
                        super::ReferencePhase::Expression,
                        "block.binding",
                        "block_step",
                    );
                    let v = self.eval(d.body, env)?;
                    self.put(env, d.symbol, v, d.span)?;
                }
                Step::Evaluate { binding, body } => {
                    let at = self.p.node(*body).span;
                    if let Some(symbol) = binding {
                        self.prepare_binding(env, *symbol, at)?;
                    }
                    #[cfg(feature = "backend-audit")]
                    let _phase = self.trace_phase(
                        super::ReferencePhase::Expression,
                        "block.step",
                        "block_step",
                    );
                    let v = self.eval(*body, env)?;
                    if let Some(symbol) = binding {
                        self.put(env, *symbol, v, at)?;
                    }
                }
                _ => {}
            }
        }
        Ok(tail.map_or(Evaluation::Value(V::Unit), |id| Evaluation::Next(id, env)))
    }
}

impl Eval<'_> {
    #[inline(always)]
    pub(super) fn block_frame(&mut self, expr: ExprId, parent: LexicalEnv, span: Span) -> R<usize> {
        self.frame_with_slots(
            parent,
            self.block_layout(expr, span)?,
            span,
            super::frames::BindingSlots::default(),
        )
    }

    pub(in crate::hir_eval) fn execute(&mut self, v: V, span: Span) -> R<V> {
        self.before_force(span)?;
        let result = self.execute_action(v, span)?;
        super::super::cancellation::checkpoint(span)?;
        Ok(result)
    }

    #[inline(always)]
    pub(super) fn before_force(&self, span: Span) -> R<()> {
        super::super::cancellation::checkpoint(span)?;
        if self.effects > 1 {
            self.check_native_bridge(span)?;
        }
        Ok(())
    }

    #[inline(always)]
    pub(super) fn check_action_block_depth(&self, span: Span) -> R<()> {
        if self.effects >= 128 {
            return Err(error(
                span,
                "prototype action recursion limit (128) exceeded",
            ));
        }
        Ok(())
    }

    /// Force one independently admitted, callback-free context leaf using
    /// today's host grants and the same adapter as the reference evaluator.
    /// The caller owns the authored Execute charge, if any.
    pub(super) fn execute_context_leaf(&mut self, action: &Action, span: Span) -> R<V> {
        super::host_leaf::execute(self, action, span)
    }

    fn require_action(value: V, span: Span) -> R<Rc<Action>> {
        match value {
            V::Action(action) => Ok(action),
            _ => Err(error(span, "expected a suspended action")),
        }
    }

    pub(super) fn reject_non_action_entry(&self, value: V, span: Span) -> R<V> {
        self.before_force(span)?;
        Self::require_action(value, span)?;
        Err(invariant(
            span,
            "verified non-action entry returned an action",
        ))
    }

    #[cfg(feature = "vm-only-qualification")]
    fn execute_action(&mut self, _v: V, span: Span) -> R<V> {
        Err(invariant(
            span,
            "recursive HIR action execution is unavailable in the VM-only qualification build",
        ))
    }

    #[cfg(not(feature = "vm-only-qualification"))]
    fn execute_action(&mut self, v: V, span: Span) -> R<V> {
        let action = Self::require_action(v, span)?;
        // Verified VM host leaves use execute_context_leaf, not this
        // recursive action driver (which can act even without Eval::eval).
        if self.backend == crate::ExecutionBackend::Vm {
            return Err(invariant(
                span,
                "VM backend refused reference action execution",
            ));
        }
        if let Some(result) = effects::apply_action(&action, self, span) {
            return result;
        }
        if let Some(result) = native::apply_action(&action, self, span) {
            return result;
        }
        match action.as_ref() {
            Action::Context(_) => self.force_context(action, span),
            Action::Library(..) => Err(invariant(span, "unknown standard library action")),
            Action::IoRead(_) | Action::IoWrite(..) | Action::IoExists(_) | Action::IoPrint(_) => {
                Err(invariant(span, "fallible I/O action has no implementation"))
            }
            Action::CsvRead(..)
            | Action::CsvWrite(..)
            | Action::DataRead(..)
            | Action::DataWrite(..)
            | Action::DataFold(..) => {
                Err(invariant(span, "fallible CSV action has no implementation"))
            }
            Action::Block { expr, env } => {
                let p = self.p;
                let ExprKind::Block { steps, tail, .. } = &p.node(*expr).kind else {
                    return Err(error(span, "invalid action expression in typed HIR"));
                };
                self.check_action_block_depth(span)?;
                self.effects += 1;
                let result = self.block_in(*expr, steps, *tail, env.clone(), p.node(*expr).span);
                self.effects -= 1;
                result
            }
        }
    }
}
