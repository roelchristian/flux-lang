//! Checked application, partial application and environment specialization.
use super::{
    call_args::CallArgs,
    evidence::{
        callable_lift, dynamic_schema_operation, fit_instance, fun_arg, result_type,
        type_heap_bytes, FrameEvidence,
    },
    execution::Evaluation,
    measure::Event,
    primitives::{operation_arity, witnessed_op},
    Eval, LexicalEnv,
};
use crate::{
    hir::{CallableDescriptor, EvidencePlan, ExprId, Span},
    hir_eval::{
        error, invariant, projection,
        relational::query::retained_filter_predicate,
        resources,
        value::{BoundArgs, CallableOrigin, Fun},
        wide, Action, Function, R, V,
    },
    types::Type,
};
use std::rc::Rc;

/// An exact, unbound closed unary callback handed off by native demand.
/// Retain the same immutable function rather than cloning its declared
/// input/output types or copying a specialized `Fun` for application.
/// This does not establish that an image owns the body: the machine checks
/// that separately, immediately before taking the ordinary frame lease.
#[derive(Clone)]
pub(super) struct ClosedNativeUnary(Rc<Fun>);

impl ClosedNativeUnary {
    pub(super) fn capture(callback: &V, signature: &Type) -> Option<Self> {
        let V::Fun(fun) = callback else {
            return None;
        };
        let Function::User { descriptor, .. } = &fun.code else {
            return None;
        };
        (matches!(signature, Type::Fun(..))
            && fun.bound.is_none()
            && descriptor.formals.len() == 1
            && !descriptor.open_rows
            && descriptor.shape_contract.is_none()
            && matches!(descriptor.evidence, EvidencePlan::Closed)
            && &descriptor.declared == signature
            && fun
                .instance
                .as_ref()
                .is_none_or(|actual| actual == signature))
        .then(|| Self(Rc::clone(fun)))
    }

    fn user(&self) -> (&CallableDescriptor, &LexicalEnv) {
        let Function::User { descriptor, env } = &self.0.code else {
            unreachable!("closed native callback is a user function");
        };
        (descriptor, env)
    }

    pub(super) fn body(&self) -> ExprId {
        self.user().0.body
    }

    pub(super) fn environment(&self) -> &LexicalEnv {
        self.user().1
    }

    pub(super) fn matches_descriptor(&self, expected: &CallableDescriptor) -> bool {
        std::ptr::eq(self.user().0, expected)
    }
}

/// Borrow the descriptor from the exact root value already resolved by
/// the VM. Admitted callable bodies have unique owners; the runtime only
/// creates user descriptors from that prepared graph. A matching type
/// alone cannot substitute a different declaration, closure, or partial.
pub(super) struct ClosedSmallRoot<'a>(&'a CallableDescriptor);

impl<'a> ClosedSmallRoot<'a> {
    pub(super) fn borrow(
        callable: &'a V,
        body: ExprId,
        arity: usize,
        signature: Option<&Type>,
    ) -> Option<Self> {
        let V::Fun(fun) = callable else {
            return None;
        };
        let Function::User {
            descriptor,
            env: LexicalEnv::Linked(0),
        } = &fun.code
        else {
            return None;
        };
        (descriptor.body == body
            && descriptor.formals.len() == arity
            && fun.bound.is_none()
            && !descriptor.open_rows
            && descriptor.shape_contract.is_none()
            && matches!(descriptor.evidence, EvidencePlan::Closed)
            && signature.is_none_or(|ty| ty == &descriptor.declared)
            && fun
                .instance
                .as_ref()
                .is_none_or(|ty| ty == &descriptor.declared))
        .then_some(Self(descriptor))
    }
}

impl Eval<'_> {
    pub(in crate::hir_eval) fn apply_one(&mut self, f: V, arg: V, span: Span) -> R<V> {
        self.apply_args(f, CallArgs::unary(arg), None, None, span)
    }
    pub(in crate::hir_eval) fn apply_unary(
        &mut self,
        f: V,
        arg: V,
        input: Type,
        output: Type,
        span: Span,
    ) -> R<V> {
        let args = if matches!(&f, V::Fun(f) if matches!(f.code, Function::Core(..))) {
            // Primitive kernels still take owned buffers at this boundary.
            self.record(Event::UnaryValueBuffer);
            CallArgs::Owned(vec![arg])
        } else {
            CallArgs::unary(arg)
        };
        self.apply_args(f, args, Some(CallArgs::unary(input)), Some(output), span)
    }

    /// Prepare the final operand of an independently checked native demand.
    /// Retain the same scratch lease as an ordinary saturated core application.
    pub(super) fn prepare_native_saturation(
        &mut self,
        function: Rc<Fun>,
        argument: V,
        input: &Type,
        tail_target: bool,
        span: Span,
    ) -> R<BoundArgs> {
        self.begin_native_application(&function, tail_target, span)?;
        let function = Rc::unwrap_or_clone(function);
        let prefix = function.bound.as_deref().ok_or_else(|| {
            invariant(span, "verified native saturation lost its argument prefix")
        })?;
        admit_args(
            Some(prefix),
            CallArgs::unary(argument),
            std::iter::once(input),
            false,
            span,
        )
    }

    /// An unbound unary terminal keeps its operand in the native cursor and
    /// needs no copied prefix. Charge the same application checkpoint.
    pub(super) fn begin_native_application(
        &mut self,
        function: &Rc<Fun>,
        tail_target: bool,
        span: Span,
    ) -> R<()> {
        self.begin_application(span, tail_target)?;
        if self.execution_metrics.is_some() && Rc::strong_count(function) > 1 {
            self.record(Event::SharedCallableCopy);
        }
        Ok(())
    }

    /// Same authored application boundary but never transfers into a Flux
    /// body. Used only by the strict startup join over verified bare fields.
    pub(in crate::hir_eval) fn apply_join_projection(
        &mut self,
        f: V,
        arg: V,
        input: Type,
        output: Type,
        span: Span,
    ) -> R<V> {
        let invalid = || {
            invariant(
                span,
                "verified eager join requires a bare native projection",
            )
        };
        if !matches!(&f, V::Fun(f) if f.bound.is_none() && matches!(f.code, Function::Projection(..)))
        {
            return Err(invalid());
        }
        let mark = self.frames.len();
        let frame_free = Self::application_frame_free(&f, 1, Some(&output));
        let pending = self.prepare_apply(
            f,
            CallArgs::unary(arg),
            Some(CallArgs::unary(input)),
            Some(output),
            span,
            None,
        )?;
        if !matches!(pending, Evaluation::Value(_)) {
            return Err(invalid());
        }
        self.finish_application(pending, mark, frame_free)
    }

    /// Release activations created by a completed synchronous scope if its
    /// only outgoing value cannot refer to those activations. Evaluation
    /// installs bindings only into fresh frames; older frames do not gain
    /// references during the call. A lexical Raise can carry a value unlike
    /// the checked success type, so callers use this only after success.
    pub(super) fn finish_frame_scope(
        &mut self,
        mark: usize,
        value: &V,
        checked_frame_free: impl FnOnce(&Self) -> bool,
    ) {
        if self.frames.len() <= mark {
            return;
        }
        // A root-linked closure or lexical suspension has no younger
        // environment. Do not extend this exception to partial applications,
        // opaque actions, or aggregates containing callables.
        let native_solver = |value: &V| {
            matches!(value, V::Fun(f)
                if f.bound.is_none() && matches!(f.code, Function::LinearSolver(_)))
        };
        let root_only = match value {
            // A sealed solver never owns a lexical frame. Returning the
            // factory result may therefore release its original A binding
            // even in reference mode, keeping only retained factor storage.
            V::Outcome(Ok(result)) if native_solver(result) => true,
            V::Fun(f) => {
                f.bound.is_none()
                    && matches!(
                        f.code,
                        Function::User {
                            env: LexicalEnv::Linked(0),
                            ..
                        } | Function::LinearSolver(_)
                    )
            }
            V::Action(action) => matches!(
                action.as_ref(),
                Action::Block {
                    env: LexicalEnv::Linked(0),
                    ..
                }
            ),
            _ => false,
        };
        if root_only || checked_frame_free(self) {
            self.frames.truncate(mark);
        } else if resources::optimized() && super::captures::releases_owned_capture(value, mark) {
            self.record(Event::OwnedCaptureReclaim);
            self.frames.truncate(mark);
        }
    }

    /// Use the lexical instance if a declaration's result is still generic
    /// in HIR. Never infer container contents from runtime value tags.
    pub(super) fn frame_free_at(&self, ty: &Type, env: usize) -> bool {
        ty.frame_free() || (self.type_scope(env).is_some() && self.type_at(ty, env).frame_free())
    }

    /// Keep intermediate callback closures alive until the whole checked
    /// operation succeeds, then release frames that cannot escape in its output.
    pub(in crate::hir_eval) fn checked_frame_scope(
        &mut self,
        output: &Type,
        run: impl FnOnce(&mut Self) -> R<V>,
    ) -> R<V> {
        let mark = self.frames.len();
        let value = run(self)?;
        self.finish_checked_frame_scope(mark, &value, output);
        Ok(value)
    }

    /// Complete the same scope after a VM-owned callback continuation.
    pub(super) fn finish_checked_frame_scope(&mut self, mark: usize, value: &V, output: &Type) {
        self.finish_frame_scope(mark, value, |_| output.frame_free());
    }

    pub(in crate::hir_eval) fn stream_frame_scope(
        &mut self,
        accumulator: &Type,
        run: impl FnOnce(&mut Self) -> R<V>,
    ) -> R<V> {
        self.checked_frame_scope(accumulator, run)
    }

    /// Apply both stages of a curried callback, in order, without losing
    /// the checked intermediate function type at the first application.
    pub(in crate::hir_eval) fn apply_dyadic(
        &mut self,
        f: &V,
        a: (V, &Type),
        b: (V, &Type),
        out: &Type,
        span: Span,
    ) -> R<V> {
        if scalar_dyadic_prefix(f, a.1, b.1, out) {
            return self.apply_scalar_dyadic(f, a, || Ok(b.0), b.1, out, span);
        }
        self.checked_frame_scope(out, |eval| {
            let residual = Type::Fun(Box::new(b.1.clone()), Box::new(out.clone()));
            let partial = eval.apply_unary(f.clone(), a.0, a.1.clone(), residual, span)?;
            eval.apply_unary(partial, b.0, b.1.clone(), out.clone(), span)
        })
    }

    /// No observable body runs when the first operand only binds a scalar
    /// prefix. Preserve its call checkpoint before extracting the next cell;
    /// a later extraction or call still cannot hide an earlier fuel fault.
    fn apply_scalar_dyadic(
        &mut self,
        f: &V,
        a: (V, &Type),
        next: impl FnOnce() -> R<V>,
        b: &Type,
        out: &Type,
        span: Span,
    ) -> R<V> {
        let mark = self.frames.len();
        let pending = self.prepare_scalar_dyadic(f, a, next, b, out, span)?;
        self.finish_application(pending, mark, true)
    }

    /// Consume the inline packet before entering a recursively reentered
    /// evaluator. In debug builds our bridge must not carry these transient
    /// operands through the entire nested application.
    #[inline(never)]
    pub(super) fn prepare_scalar_dyadic(
        &mut self,
        f: &V,
        a: (V, &Type),
        next: impl FnOnce() -> R<V>,
        b: &Type,
        out: &Type,
        span: Span,
    ) -> R<Evaluation> {
        self.elide_scalar_prefix(span)?;
        self.prepare_apply(
            f.clone(),
            CallArgs::Binary([a.0, next()?]),
            Some(CallArgs::Binary([a.1.clone(), b.clone()])),
            Some(out.clone()),
            span,
            None,
        )
    }

    /// Apply checked curried stages for one aligned, rank or Cartesian cell.
    /// The caller determines whether cell extraction must finish before any
    /// callback stage (for example, when creating tracked rank-cell views).
    pub(in crate::hir_eval) fn apply_curried_cells(
        &mut self,
        (callback, mut signature): (&V, &Type),
        cells: impl IntoIterator<Item = R<V>>,
        output: &Type,
        span: Span,
    ) -> R<V> {
        let mut cells = cells.into_iter();
        if cells.size_hint() == (2, Some(2)) {
            if let Type::Fun(a, residual) = signature {
                if let Type::Fun(b, result) = residual.as_ref() {
                    if result.as_ref() == output && scalar_dyadic_prefix(callback, a, b, output) {
                        return self.apply_scalar_dyadic(
                            callback,
                            (cells.next().expect("first cell")?, a),
                            || cells.next().expect("second cell"),
                            b,
                            output,
                            span,
                        );
                    }
                }
            }
        }
        self.checked_frame_scope(output, |eval| {
            let mut current = callback.clone();
            for value in cells {
                let Type::Fun(input, rest) = signature else {
                    return Err(invariant(span, "missing checked cell callback argument"));
                };
                current =
                    eval.apply_unary(current, value?, (**input).clone(), (**rest).clone(), span)?;
                signature = rest;
            }
            Ok(current)
        })
    }

    pub(in crate::hir_eval) fn apply_checked(
        &mut self,
        f: V,
        args: Vec<V>,
        supplied_types: Option<Vec<Type>>,
        out_type: Option<Type>,
        span: Span,
    ) -> R<V> {
        self.apply_args(
            f,
            CallArgs::Owned(args),
            supplied_types.map(CallArgs::Owned),
            out_type,
            span,
        )
    }

    pub(in crate::hir_eval) fn apply_args(
        &mut self,
        f: V,
        args: CallArgs<V>,
        supplied_types: Option<CallArgs<Type>>,
        out_type: Option<Type>,
        span: Span,
    ) -> R<V> {
        // Preparing a saturated user call itself creates the frame, before
        // eval can establish the inner scope for its body.
        let mark = self.frames.len();
        let frame_free = Self::application_frame_free(&f, args.len(), out_type.as_ref());
        let pending = self.prepare_apply(f, args, supplied_types, out_type, span, None)?;
        self.finish_application(pending, mark, frame_free)
    }

    pub(super) fn application_frame_free(f: &V, width: usize, output: Option<&Type>) -> bool {
        let checked_output = output.or_else(|| match f {
            V::Fun(f) => f.instance.as_ref().map(|sig| result_type(sig, width)),
            _ => None,
        });
        checked_output.is_some_and(Type::frame_free)
    }

    pub(super) fn finish_application(
        &mut self,
        pending: Evaluation,
        mark: usize,
        frame_free: bool,
    ) -> R<V> {
        #[cfg(feature = "backend-audit")]
        let _phase = self
            .reference_audit
            .and_then(super::audit::ReferenceAudit::trace)
            .and_then(|trace| trace.application(matches!(pending, Evaluation::ShapeReturn(..))));
        let (value, body_type) = match pending {
            Evaluation::Value(value) => (value, None),
            Evaluation::Next(body, scope) | Evaluation::Guarded(body, scope) => {
                (self.eval(body, scope)?, Some((body, scope)))
            }
            Evaluation::SelectedArm { .. } => {
                unreachable!("application preparation does not select a pattern")
            }
            Evaluation::ShapeReturn(body, scope, mut guard) => {
                let value = self.eval(body, scope)?;
                self.check_shape_return(&mut guard, &value)?;
                (value, Some((body, scope)))
            }
        };
        self.finish_frame_scope(mark, &value, |eval| {
            frame_free
                || body_type
                    .is_some_and(|(body, env)| eval.frame_free_at(&eval.p.node(body).ty, env))
        });
        Ok(value)
    }

    pub(super) fn elide_scalar_prefix(&mut self, span: Span) -> R<()> {
        self.begin_application(span, false)?;
        self.record(Event::ElidedScalarPrefix);
        Ok(())
    }

    fn begin_application(&mut self, span: Span, has_tail_target: bool) -> R<()> {
        self.tick(span)?;
        self.record(Event::PrepareCall);
        // Native operations may synchronously invoke arbitrary user code
        // again. Do not retain an unbounded chain of native stack frames.
        if !has_tail_target && (self.depth > 1 || self.effects > 1) {
            self.check_native_bridge(span)?;
        }
        Ok(())
    }

    /// A verified contiguous register window already owns each operand.
    /// Only unbound, root-owned declarations with closed primitive formals
    /// and no shape guard may take this branch. Call charging, frame reuse,
    /// and slot admission remain the same as in the inline application ABI.
    pub(super) fn prepare_register_call(
        &mut self,
        callable: V,
        window: &mut [Option<V>],
        span: Span,
        mark: usize,
    ) -> R<(crate::hir::ExprId, usize)> {
        self.begin_application(span, true)?;
        let invalid = || invariant(span, "verified register call left its execution cohort");
        let V::Fun(f) = callable else {
            return Err(invalid());
        };
        let Function::User {
            descriptor,
            env: LexicalEnv::Linked(0),
        } = &f.code
        else {
            return Err(invalid());
        };
        if f.bound.is_some()
            || descriptor.formals.len() != window.len()
            || descriptor.shape_contract.is_some()
            || !matches!(descriptor.evidence, EvidencePlan::Closed)
        {
            return Err(invalid());
        }
        self.record(Event::ClosedInstanceCall);
        let body = descriptor.body;
        let scope = self.closed_root_frame(body, mark, span)?;
        for (index, cell) in window.iter_mut().enumerate() {
            self.put_slot(scope, index, cell.take().ok_or_else(invalid)?, span)?;
        }
        Ok((body, scope))
    }

    fn closed_root_frame(&mut self, body: ExprId, mark: usize, span: Span) -> R<usize> {
        let layout = self.entry_layout(body, span)?;
        // Both verified callers have primitive inputs with no pending return
        // contract. The empty packet proves the same reclamation predicate
        // as a packet of all primitive types, but does not construct it.
        let slots = self.frames.reclaim_scalar_tail(mark, 0, &[], Some(layout));
        if slots.is_some() {
            self.record(Event::ReusedLexicalSlots);
        }
        self.frame_with_slots(
            LexicalEnv::Linked(0),
            layout,
            span,
            slots.unwrap_or_default(),
        )
    }

    /// After the pure eligibility check, cross the ordinary checked
    /// application boundary exactly once. No type bundle is consumed by
    /// this closed signature. Its caller still owns the VM continuation.
    pub(super) fn prepare_small_closed_call(
        &mut self,
        target: ClosedSmallRoot<'_>,
        args: CallArgs<V>,
        mark: usize,
        span: Span,
    ) -> R<usize> {
        self.begin_application(span, true)?;
        self.record(Event::ClosedInstanceCall);
        self.record(Event::InlineUserValues);
        let scope = self.closed_root_frame(target.0.body, mark, span)?;
        match args {
            CallArgs::Unary([a]) => self.put_slot(scope, 0, a, span)?,
            CallArgs::Binary([a, b]) => {
                self.put_slot(scope, 0, a, span)?;
                self.put_slot(scope, 1, b, span)?;
            }
            _ => unreachable!("verified small closed call has inline operands"),
        }
        Ok(scope)
    }

    /// Enter an exact native-demand callback without an owned type packet.
    /// The checked closure keeps the real lexical environment. This still
    /// opens the ordinary application/stack boundary and the same fresh
    /// frame; the machine owns the continuation and result custody.
    pub(super) fn prepare_closed_native_unary(
        &mut self,
        callback: &ClosedNativeUnary,
        argument: V,
        span: Span,
    ) -> R<(usize, bool)> {
        let (descriptor, env) = callback.user();
        let Type::Fun(_, output) = &descriptor.declared else {
            unreachable!("sealed unary callback has a function signature");
        };
        let frame_free = output.frame_free();
        self.begin_application(span, false)?;
        self.record(Event::ClosedInstanceCall);
        self.record(Event::InlineUserValues);
        let layout = self.entry_layout(descriptor.body, span)?;
        let scope = self.frame_with_slots(env.clone(), layout, span, Default::default())?;
        self.put_slot(scope, 0, argument, span)?;
        Ok((scope, frame_free))
    }

    /// Evaluate operands before reaching this point. Native callbacks and
    /// partial applications complete immediately. Only a saturated user call
    /// yields a jump to its admitted body instead of recursively invoking it.
    pub(super) fn prepare_apply(
        &mut self,
        f: V,
        args: CallArgs<V>,
        supplied_types: Option<CallArgs<Type>>,
        out_type: Option<Type>,
        span: Span,
        frame_mark: Option<&mut usize>,
    ) -> R<Evaluation> {
        self.begin_application(span, frame_mark.is_some())?;
        let V::Fun(f) = f else {
            return Err(error(span, "expected a callable function value"));
        };
        if self.execution_metrics.is_some() && Rc::strong_count(&f) > 1 {
            self.record(Event::SharedCallableCopy);
        }
        let mut f = Rc::unwrap_or_clone(f);
        let arity = match &f.code {
            Function::User { descriptor, .. } => descriptor.formals.len(),
            Function::Core(op, ..) => operation_arity(*op, span)?,
            Function::Projection(..)
            | Function::Identity
            | Function::OrderedCarrier(_)
            | Function::LinearSolver(_) => 1,
            Function::Constructor(_, arity) => *arity,
        };
        let prebound = f.bound.as_ref().map_or(0, |bound| bound.values.len());
        let count = prebound
            .checked_add(args.len())
            .filter(|count| *count <= arity)
            .ok_or_else(|| error(span, "too many arguments for function"))?;
        let signature = match &f.code {
            Function::User { descriptor, .. } => Some(&descriptor.declared),
            Function::Core(_, declared, _) => Some(declared),
            Function::Projection(..)
            | Function::Constructor(..)
            | Function::Identity
            | Function::OrderedCarrier(_)
            | Function::LinearSolver(_) => None,
        };
        let suggested = f.instance.as_ref();
        let closed_user = matches!(
            &f.code,
            Function::User { descriptor, .. } if matches!(descriptor.evidence, EvidencePlan::Closed)
        );
        let out = if count == arity && closed_user {
            // No output witness is consumed by a closed user body. Partial
            // and native calls still carry the caller's checked output.
            None
        } else {
            out_type.or_else(|| suggested.map(|sig| result_type(sig, args.len()).clone()))
        };
        if args.is_empty() && count < arity {
            // Empty tuple application leaves the existing prefix shared.
            f.instance = out;
            return Ok(Evaluation::Value(V::Fun(Rc::new(f))));
        }
        let mut types = supplied_types
            .unwrap_or_else(|| CallArgs::from_exact((0..args.len()).map(|_| Type::Var(u32::MAX))));
        let sort_key = if count == arity
            && matches!(f.origin, CallableOrigin::NativeTemplate(_))
            && matches!(f.code, Function::Core(crate::hir::CoreOp::QuerySort, ..))
        {
            let invalid = || invariant(span, "invalid returned Sort application");
            let signature = crate::hir::executable::method_signature(
                types.iter(),
                out.as_ref().ok_or_else(invalid)?,
            );
            Some(
                crate::hir_eval::relational::query::retained_sort_key(self.p, &f, &signature)
                    .ok_or_else(invalid)?,
            )
        } else {
            None
        };
        let filter_predicate = if count == arity
            && matches!(f.origin, CallableOrigin::NativeTemplate(_))
            && matches!(f.code, Function::Core(crate::hir::CoreOp::QueryFilter, ..))
        {
            let invalid = || invariant(span, "invalid retained query filter application");
            let ([input], Some(output)) = (&types[..], out.as_ref()) else {
                return Err(invalid());
            };
            let signature = Type::Fun(Box::new(input.clone()), Box::new(output.clone()));
            if signature.find_map(Type::variable_id).is_some() {
                return Err(invalid());
            }
            Some(retained_filter_predicate(self.p, &f, &signature).ok_or_else(invalid)?)
        } else {
            None
        };
        let hint = |i: usize| {
            // A contextual formal expectation can be more informative than a
            // polymorphic call's supplied expression (e.g., a higher-order ref).
            suggested
                .and_then(|sig| fun_arg(sig, i))
                .or_else(|| signature.and_then(|sig| fun_arg(sig, prebound + i)))
        };
        let (values, mut types, _scratch) = if count == arity && prebound == 0 {
            // No persistent backing or duplicate buffer for ordinary calls.
            for (i, actual) in types.iter_mut().enumerate() {
                if matches!(actual, Type::Var(_)) {
                    if let Some(expected) = hint(i) {
                        *actual = expected.clone();
                    }
                }
            }
            (args, types, None)
        } else {
            let incoming = types.iter().enumerate().map(|(i, actual)| {
                if matches!(actual, Type::Var(_)) {
                    hint(i).unwrap_or(actual)
                } else {
                    actual
                }
            });
            let bound = admit_args(f.bound.as_deref(), args, incoming, count < arity, span)?;
            if count < arity {
                self.record(Event::PartialBacking);
                f.bound = Some(Rc::new(bound));
                f.instance = out;
                return Ok(Evaluation::Value(V::Fun(Rc::new(f))));
            }
            // The copy remains charged while the saturated dispatch owns its
            // argument storage; any other aliases still share the old lease.
            f.bound = None;
            (
                CallArgs::Owned(bound.values),
                CallArgs::Owned(bound.types),
                Some(bound._memory),
            )
        };
        let context_origin = f.context_origin();
        match f.code {
            Function::User { descriptor, env } => {
                let body = descriptor.body;
                let declared = &descriptor.declared;
                let shape_return = self.shape_call(&descriptor, &values, span)?;
                let admission = |reason| error(span, reason);
                let compact = match descriptor.evidence {
                    EvidencePlan::Compact(plan) => plan.encode(&types, out.as_ref()),
                    _ => None,
                };
                let mut instances = None;
                if matches!(descriptor.evidence, EvidencePlan::Closed) {
                    self.record(Event::ClosedInstanceCall);
                } else if compact.is_none() {
                    self.record(Event::StructuralInstanceCall);
                    let payload_at = |owner: &crate::types::NominalId| {
                        self.p.nominal_payload_positions.get(owner).copied()
                    };
                    for (i, arg) in types.iter().enumerate() {
                        if let Some(p) = fun_arg(declared, i) {
                            fit_instance(p, arg, &mut instances, &payload_at).map_err(admission)?;
                        }
                    }
                    if let Some(out) = out.as_ref() {
                        fit_instance(
                            result_type(declared, arity),
                            out,
                            &mut instances,
                            &payload_at,
                        )
                        .map_err(admission)?;
                    }
                }
                if !values.is_empty() && !values.is_owned() {
                    self.record(Event::InlineUserValues);
                }
                if !types.is_empty() && !types.is_owned() {
                    self.record(Event::InlineUserTypes);
                }
                let layout = self.entry_layout(body, span)?;
                let mut guarded = false;
                let mut slots = None;
                if let Some(mark) = frame_mark {
                    let linked = env.linked_frame().unwrap_or(0);
                    if linked >= *mark {
                        // A local callee may refer to younger siblings via an
                        // initializer. Protect the *entire* live prefix, not
                        // just env+1. Mutual calls sharing this lexical parent
                        // need no further promotions.
                        *mark = self.frames.len();
                        guarded = true;
                    }
                    // Dropping the old storage must precede allocation of
                    // a fresh structural evidence frame. A reused backing
                    // must not create earlier memory exhaustion there.
                    let reusable = instances.is_none().then_some(layout);
                    slots = self
                        .frames
                        .reclaim_scalar_tail(*mark, linked, &types, reusable);
                    if slots.is_some() {
                        self.record(Event::ReusedLexicalSlots);
                    }
                    guarded |= types.iter().any(may_carry_recursive_value);
                }
                let scope = self.frame_with_slots(env, layout, span, slots.unwrap_or_default())?;
                if let Some(instances) = instances {
                    self.record(Event::InstanceFrame);
                    self.record(Event::StructuralInstanceFrame);
                    self.frames[scope].evidence =
                        FrameEvidence::Structural(instances.into_frame().map_err(admission)?);
                } else if let Some(evidence) = compact.filter(|id| !id.is_empty()) {
                    self.record(Event::InstanceFrame);
                    self.record(Event::CompactInstanceFrame);
                    self.frames[scope].evidence =
                        FrameEvidence::Compact(Rc::clone(&descriptor), evidence);
                }
                for (index, value) in values.into_iter().enumerate() {
                    self.put_slot(scope, index, value, span)?;
                }
                Ok(if let Some(guard) = shape_return {
                    Evaluation::ShapeReturn(body, scope, guard)
                } else if guarded {
                    Evaluation::Guarded(body, scope)
                } else {
                    Evaluation::Next(body, scope)
                })
            }
            Function::Core(op, ty, schema) => {
                let mut values = values.into_vec();
                let out = out.as_ref().unwrap_or_else(|| result_type(&ty, arity));
                if let Some(key) = sort_key {
                    // Only this checked saturation reifies the stored key.
                    let callback = std::mem::replace(&mut values[0], V::Unit);
                    values[0] = Self::specialize_result(callback, key.clone());
                    types[0] = key;
                }
                let _predicate_memory = if let Some(predicate) = filter_predicate {
                    let invalid = || invariant(span, "retained query filter changed its input row");
                    let ([V::Fun(callback), V::Query(query)], Type::Fun(row, _)) =
                        (&mut values[..], &predicate)
                    else {
                        return Err(invalid());
                    };
                    if !query.matches_row(row) {
                        return Err(invalid());
                    }
                    let bytes = type_heap_bytes(&predicate).map_err(|why| error(span, why))?;
                    let memory = resources::reserve(bytes).map_err(|why| error(span, why))?;
                    // The closed Mapper witness supplies the row at demand.
                    // Remove the earlier symbolic instance from this copy.
                    Rc::make_mut(callback).instance = None;
                    types[0] = predicate;
                    Some(memory)
                } else {
                    None
                };
                let value = if let Some(origin) = context_origin {
                    self.construct_referenced_context((op, &ty, origin), values, &types, out, span)?
                } else if let Some(owner) = self.ordered_effect_owner(op, out) {
                    self.ordered_context(op, owner, values, &types, out, span)?
                } else if let Some(op) = witnessed_op(op) {
                    self.witnessed_core(op, values, &types, out, schema.as_ref(), span)?
                } else {
                    let mode = callable_lift(op, &types).map_err(|m| error(span, m))?;
                    let instance_schema = if dynamic_schema_operation(op) {
                        self.p.instance_schema(out).or(schema)
                    } else {
                        schema
                    };
                    self.core(op, values, out, instance_schema.as_ref(), mode, span)?
                };
                wide::guard_embedded(value)
                    .map(Evaluation::Value)
                    .map_err(|m| error(span, m))
            }
            Function::Constructor(id, _) => self
                .make_variant(id, values.into_vec(), span)
                .map(Evaluation::Value),
            Function::OrderedCarrier(carrier) => {
                let arg = values
                    .into_iter()
                    .next()
                    .expect("checked carrier callback arity");
                let wrapped = self.apply_unary(
                    carrier.callback.clone(),
                    arg,
                    carrier.input.clone(),
                    carrier.output.clone(),
                    span,
                )?;
                projection("value", wrapped, span).map(Evaluation::Value)
            }
            Function::LinearSolver(solver) => solver
                .solve(
                    values.into_iter().next().expect("checked solver arity"),
                    self,
                    span,
                )
                .map(Evaluation::Value),
            Function::Identity => Ok(Evaluation::Value(
                values.into_iter().next().expect("checked identity arity"),
            )),
            Function::Projection(field, slot) => crate::hir_eval::value::projection_at(
                &field,
                slot,
                values.into_iter().next().expect("checked arity"),
                span,
            )
            .map(Evaluation::Value),
        }
    }
}

/// The descriptor and any lexical specialization must agree exactly with the
/// same two primitive operands and result. A one-stage function returning
/// a callable can execute arbitrary code before its residual is applied.
pub(super) fn scalar_dyadic_prefix(f: &V, a: &Type, b: &Type, out: &Type) -> bool {
    let V::Fun(f) = f else {
        return false;
    };
    let Function::User { descriptor, .. } = &f.code else {
        return false;
    };
    if f.bound.is_some()
        || descriptor.formals.len() != 2
        || descriptor.shape_contract.is_some()
        || ![a, b, out].iter().all(|ty| matches!(ty, Type::Prim(_)))
    {
        return false;
    }
    let agrees = |ty: &Type| {
        fun_arg(ty, 0) == Some(a) && fun_arg(ty, 1) == Some(b) && result_type(ty, 2) == out
    };
    agrees(&descriptor.declared) && f.instance.as_ref().is_none_or(agrees)
}

/// Pre-admit the retained prefix or a saturated copy of an existing prefix.
/// Adopt owned inputs directly if no earlier arguments need to be prepended;
/// small inline inputs acquire their persistent buffer only here.
fn admit_args<'a>(
    prefix: Option<&'a BoundArgs>,
    incoming: CallArgs<V>,
    types: impl ExactSizeIterator<Item = &'a Type> + Clone,
    retained: bool,
    span: Span,
) -> R<BoundArgs> {
    let failure = || error(span, resources::TRACKED_MEMORY_LIMIT);
    let old_values = prefix.map_or(&[][..], |bound| &bound.values);
    let old_types = prefix.map_or(&[][..], |bound| &bound.types);
    let value_slots = if old_values.is_empty() {
        incoming.capacity()
    } else {
        old_values
            .len()
            .checked_add(incoming.len())
            .ok_or_else(failure)?
    };
    let type_slots = old_types
        .len()
        .checked_add(types.len())
        .ok_or_else(failure)?;
    let bytes = value_slots
        .checked_mul(size_of::<V>())
        .and_then(|bytes| bytes.checked_add(type_slots.checked_mul(size_of::<Type>())?))
        .and_then(|bytes| {
            // A retained Rc needs a header and two reference counters.
            bytes.checked_add(if retained {
                size_of::<BoundArgs>() + 2 * size_of::<usize>()
            } else {
                0
            })
        })
        .ok_or_else(failure)?;
    let bytes = old_types
        .iter()
        .chain(types.clone())
        .try_fold(bytes, |bytes, ty| {
            bytes
                .checked_add(type_heap_bytes(ty)?)
                .ok_or(resources::TRACKED_MEMORY_LIMIT)
        })
        .map_err(|why| error(span, why))?;
    let memory = resources::reserve(bytes).map_err(|why| error(span, why))?;
    let values = if old_values.is_empty() {
        incoming.into_vec()
    } else {
        let mut values = Vec::new();
        values
            .try_reserve_exact(value_slots)
            .map_err(|_| failure())?;
        values.extend_from_slice(old_values);
        values.extend(incoming);
        values
    };
    let mut checked_types = Vec::new();
    checked_types
        .try_reserve_exact(type_slots)
        .map_err(|_| failure())?;
    checked_types.extend(old_types.iter().chain(types).cloned());
    Ok(BoundArgs {
        values,
        types: checked_types,
        _memory: memory,
    })
}

// Structurally finite collections of scalars have bounded value nesting,
// independent of array/sequence length. Opaque nominals, functions, actions
// and open rows may grow recursive structure on each iteration. Keep their
// transitions checked without re-entering Rust evaluation recursively.
pub(super) fn may_carry_recursive_value(ty: &Type) -> bool {
    ty.find_map(|node| {
        (matches!(
            node,
            Type::Nominal(_) | Type::Fun(..) | Type::Action(_) | Type::Var(_) | Type::ApplyCtor(..)
        ) || matches!(node, Type::Applied(..) if node.array_element().is_none())
            || matches!(node, Type::Record(row) if row.tail.is_some()))
        .then_some(())
    })
    .is_some()
}

#[cfg(test)]
mod tests {
    use super::super::Control;
    use super::*;
    use crate::{
        hir_eval::value::function,
        resolve::SymbolId,
        types::{Prim, Row},
    };

    #[test]
    fn transitus_c03_small_borrow_refuses_same_type_wrong_owner_and_instance() {
        let parsed =
            crate::parser::parse("first(x:z):z := + x 1z\nsecond(x:z):z := + x 2z\n").unwrap();
        let prepared = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
        let hir = prepared.hir();
        let mut descriptors = hir
            .groups
            .iter()
            .flatten()
            .map(|definition| hir.callable_descriptor(definition.body).unwrap());
        let first = descriptors.next().unwrap();
        let second = descriptors.next().unwrap();
        assert_eq!(first.declared, second.declared);
        let root = |descriptor| {
            function(Function::User {
                descriptor,
                env: LexicalEnv::Linked(0),
            })
        };
        let correct = root(Rc::clone(&first));
        assert!(ClosedSmallRoot::borrow(&correct, first.body, 1, Some(&first.declared)).is_some());
        assert!(ClosedSmallRoot::borrow(&root(second), first.body, 1, None).is_none());
        assert!(ClosedSmallRoot::borrow(&correct, first.body, 2, None).is_none());
        let captured = function(Function::User {
            descriptor: Rc::clone(&first),
            env: LexicalEnv::Linked(1),
        });
        assert!(ClosedSmallRoot::borrow(&captured, first.body, 1, None).is_none());
        let V::Fun(mut specialized) = correct else {
            panic!("constructed root callable");
        };
        Rc::make_mut(&mut specialized).instance = Some(Type::Prim(Prim::Z));
        assert!(ClosedSmallRoot::borrow(&V::Fun(specialized), first.body, 1, None).is_none());
    }

    #[test]
    fn transitus_c03_borrowed_direct_and_indirect_keep_controlled_checkpoints() {
        use crate::hir_eval::cancellation::{during_poll_countdown, CANCELLED};
        use crate::{CancellationToken, ExecutionBackend, FsInput, RuntimeOptions};

        let source = "add(a:z,b:z):z := + a b\ninc(a:z):z := + a 1z\n\
                      invoke(a:z):z := @ &inc (add a 1z)\n\
                      ! =>\n    ? =>\n        == (invoke 40z) 42z : 0n\n        _ : 1n\n";
        let parsed = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, cutoff| {
                let token = CancellationToken::new();
                let mut output = Vec::new();
                let result = backend.during(|| {
                    during_poll_countdown(cutoff, || {
                        prepared.run_with_host_cancellation(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            &token,
                        )
                    })
                });
                (result.map(|exit| exit.status), output, token.is_cancelled())
            };
            assert!(
                (0..128).any(|cutoff| {
                    let reference = run(ExecutionBackend::Hir, cutoff);
                    assert_eq!(
                        reference,
                        run(ExecutionBackend::Vm, cutoff),
                        "poll {cutoff}"
                    );
                    assert!(reference.1.is_empty());
                    match reference.0 {
                        Ok(status) => {
                            assert_eq!(status, 0);
                            true
                        }
                        Err(error) => {
                            assert_eq!(error.message, format!("R0001: {CANCELLED}"));
                            assert!(reference.2);
                            false
                        }
                    }
                }),
                "never reached the successful uncancelled exit"
            );
        }
    }

    #[test]
    fn partial_argument_slots_and_type_payload_follow_last_alias() {
        let _scope = resources::enter(resources::RuntimeOptions::default()).unwrap();
        let before = resources::available_memory();
        let field = "largefield".repeat(512);
        let ty = Type::Record(Row {
            fields: vec![(field.clone(), Type::Seq(Box::new(Type::Prim(Prim::Z))))],
            tail: None,
        });
        let prefix = || {
            admit_args(
                None,
                CallArgs::unary(V::Unit),
                [&ty].into_iter(),
                true,
                Span::default(),
            )
        };
        let V::Fun(mut fun) = function(Function::Constructor(SymbolId(0), 2)) else {
            panic!("constructor is callable");
        };
        assert_eq!(resources::available_memory(), before);
        Rc::get_mut(&mut fun).unwrap().bound =
            Some(Rc::new(prefix().map_err(Control::into_error).unwrap()));
        let lease_bytes = before - resources::available_memory();
        assert!(lease_bytes >= field.len() + size_of::<V>() + size_of::<Type>());

        // The outer callable is cloned for new checked evidence; its prefix is not.
        let u = Type::Prim(Prim::Unit);
        let V::Fun(alias) = Eval::specialize_result(
            V::Fun(fun.clone()),
            Type::Fun(Box::new(u.clone()), Box::new(u)),
        ) else {
            panic!("specialization preserves the callable");
        };
        assert!(!Rc::ptr_eq(&fun, &alias));
        assert!(Rc::ptr_eq(
            fun.bound.as_ref().unwrap(),
            alias.bound.as_ref().unwrap(),
        ));
        assert_eq!(resources::available_memory(), before - lease_bytes);

        // A newly allocated backing is distinct, even with equal values and type evidence.
        let separate = prefix().map_err(Control::into_error).unwrap();
        assert_eq!(resources::available_memory(), before - 2 * lease_bytes);
        drop(separate);
        drop(fun);
        assert_eq!(resources::available_memory(), before - lease_bytes);
        drop(alias);
        assert_eq!(resources::available_memory(), before);
    }

    #[test]
    fn saturated_copy_charges_duplicate_slots_and_releases_its_scratch() {
        let _scope = resources::enter(resources::RuntimeOptions::default()).unwrap();
        let before = resources::available_memory();
        let ty = Type::Prim(Prim::Unit);
        let prefix = admit_args(
            None,
            CallArgs::unary(V::Unit),
            [&ty].into_iter(),
            true,
            Span::default(),
        )
        .map_err(Control::into_error)
        .unwrap();
        let remaining = resources::available_memory();
        let merged = admit_args(
            Some(&prefix),
            CallArgs::unary(V::Unit),
            [&ty].into_iter(),
            false,
            Span::default(),
        )
        .map_err(Control::into_error)
        .unwrap();
        assert_eq!(merged.values.len(), 2);
        assert_eq!(merged.types, [&ty, &ty].map(|item| item.clone()));
        assert_eq!(
            remaining - resources::available_memory(),
            2 * (size_of::<V>() + size_of::<Type>()),
        );
        drop(merged);
        assert_eq!(resources::available_memory(), remaining);
        drop(prefix);
        assert_eq!(resources::available_memory(), before);
    }
}
