//! Checked application, partial application and environment specialization.
use super::{
    evidence::{
        callable_lift, dynamic_schema_operation, fit_instance, fun_arg, result_type,
        type_heap_bytes, FrameEvidence,
    },
    execution::Evaluation,
    measure::Event,
    primitives::{operation_arity, witnessed_op},
    Eval,
};
use crate::{
    hir::{EvidencePlan, Span},
    hir_eval::{
        error, invariant, projection, resources, value::BoundArgs, wide, Action, Function, R, V,
    },
    types::Type,
};
use std::rc::Rc;

impl Eval<'_> {
    pub(in crate::hir_eval) fn apply(&mut self, f: V, args: Vec<V>, span: Span) -> R<V> {
        self.apply_checked(f, args, None, None, span)
    }
    pub(in crate::hir_eval) fn apply_unary(
        &mut self,
        f: V,
        arg: V,
        input: Type,
        output: Type,
        span: Span,
    ) -> R<V> {
        self.record(Event::UnaryValueBuffer);
        self.apply_checked(f, vec![arg], Some(vec![input]), Some(output), span)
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
        let root_only = match value {
            V::Fun(f) => f.bound.is_none() && matches!(f.code, Function::User { env: 0, .. }),
            V::Action(action) => matches!(action.as_ref(), Action::Block { env: 0, .. }),
            _ => false,
        };
        if root_only || checked_frame_free(self) {
            self.frames.truncate(mark);
        }
    }

    /// Use the lexical instance if a declaration's result is still generic
    /// in HIR. Never infer container contents from runtime value tags.
    pub(super) fn frame_free_at(&self, ty: &Type, env: usize) -> bool {
        frame_free_type(ty)
            || (self.type_scope(env).is_some() && frame_free_type(&self.type_at(ty, env)))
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
        self.finish_frame_scope(mark, &value, |_| frame_free_type(output));
        Ok(value)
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
        self.checked_frame_scope(out, |eval| {
            let residual = Type::Fun(Box::new(b.1.clone()), Box::new(out.clone()));
            let partial = eval.apply_unary(f.clone(), a.0, a.1.clone(), residual, span)?;
            eval.apply_unary(partial, b.0, b.1.clone(), out.clone(), span)
        })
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
        // Preparing a saturated user call itself creates the frame, before
        // eval can establish the inner scope for its body.
        let mark = self.frames.len();
        let checked_output = out_type.as_ref().or_else(|| match &f {
            V::Fun(f) => f.instance.as_ref().map(|sig| result_type(sig, args.len())),
            _ => None,
        });
        let frame_free = checked_output.is_some_and(frame_free_type);
        let (value, body_type) =
            match self.prepare_apply(f, args, supplied_types, out_type, span, None)? {
                Evaluation::Value(value) => (value, None),
                Evaluation::Next(body, scope) | Evaluation::Guarded(body, scope) => {
                    (self.eval(body, scope)?, Some((body, scope)))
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

    /// Evaluate operands before reaching this point. Native callbacks and
    /// partial applications complete immediately. Only a saturated user call
    /// yields a jump to its admitted body instead of recursively invoking it.
    pub(super) fn prepare_apply(
        &mut self,
        f: V,
        args: Vec<V>,
        supplied_types: Option<Vec<Type>>,
        out_type: Option<Type>,
        span: Span,
        frame_mark: Option<&mut usize>,
    ) -> R<Evaluation> {
        self.tick(span)?;
        self.record(Event::PrepareCall);
        // Native operations may synchronously invoke arbitrary user code
        // again. Do not retain an unbounded chain of native stack frames.
        if frame_mark.is_none() && (self.depth > 1 || self.effects > 1) {
            self.check_native_bridge(span)?;
        }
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
            Function::Projection(_) | Function::Identity | Function::OrderedCarrier(_) => 1,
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
            Function::Projection(_)
            | Function::Constructor(..)
            | Function::Identity
            | Function::OrderedCarrier(_) => None,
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
        let mut types = supplied_types.unwrap_or_else(|| vec![Type::Var(u32::MAX); args.len()]);
        let hint = |i: usize| {
            // A contextual formal expectation can be more informative than a
            // polymorphic call's supplied expression (e.g., a higher-order ref).
            suggested
                .and_then(|sig| fun_arg(sig, i))
                .or_else(|| signature.and_then(|sig| fun_arg(sig, prebound + i)))
        };
        let (mut values, types, _scratch) = if count == arity && prebound == 0 {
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
            (bound.values, bound.types, Some(bound._memory))
        };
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
                let mut guarded = false;
                if let Some(mark) = frame_mark {
                    if env >= *mark {
                        // A local callee may refer to younger siblings via an
                        // initializer. Protect the *entire* live prefix, not
                        // just env+1. Mutual calls sharing this lexical parent
                        // need no further promotions.
                        *mark = self.frames.len();
                        guarded = true;
                    }
                    self.frames.reclaim_scalar_tail(*mark, env, &types);
                    guarded |= types.iter().any(may_carry_recursive_value);
                }
                let scope = self.frame(env, span)?;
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
                for (s, v) in descriptor.formals.iter().zip(values) {
                    self.put(scope, *s, v, span)?;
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
                let out = out.as_ref().unwrap_or_else(|| result_type(&ty, arity));
                let value = if let Some(owner) = self.ordered_effect_owner(op, out) {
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
            Function::Constructor(id, _) => {
                self.make_variant(id, values, span).map(Evaluation::Value)
            }
            Function::OrderedCarrier(carrier) => {
                let arg = values.pop().expect("checked carrier callback arity");
                let wrapped = self.apply_unary(
                    carrier.callback.clone(),
                    arg,
                    carrier.input.clone(),
                    carrier.output.clone(),
                    span,
                )?;
                projection("value", wrapped, span).map(Evaluation::Value)
            }
            Function::Identity => Ok(Evaluation::Value(
                values.pop().expect("checked identity arity"),
            )),
            Function::Projection(field) => {
                projection(&field, values.pop().expect("checked arity"), span)
                    .map(Evaluation::Value)
            }
        }
    }
}

/// Pre-admit the retained prefix or a saturated copy of an existing prefix.
/// The arguments produced by the caller already live in a temporary Vec;
/// adopt it directly if no earlier arguments need to be prepended.
fn admit_args<'a>(
    prefix: Option<&'a BoundArgs>,
    incoming: Vec<V>,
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
        incoming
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

/// Closed built-in data shapes cannot contain a lexical environment if all
/// of their children are also frame-free. In particular, visit both the
/// success and failure types of Result, not just the returned constructor.
fn frame_free_type(ty: &Type) -> bool {
    ty.find_map(|node| match node {
        Type::Prim(_)
        | Type::Never
        | Type::Seq(_)
        | Type::Tuple(_)
        | Type::Dict(..)
        | Type::Optional(_)
        | Type::Result(..)
        | Type::Table(_) => None,
        Type::Applied(..) if node.array_element().is_some() => None,
        Type::Record(row) if row.tail.is_none() => None,
        _ => Some(()),
    })
    .is_none()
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
                vec![V::Unit],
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
            vec![V::Unit],
            [&ty].into_iter(),
            true,
            Span::default(),
        )
        .map_err(Control::into_error)
        .unwrap();
        let remaining = resources::available_memory();
        let merged = admit_args(
            Some(&prefix),
            vec![V::Unit],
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
