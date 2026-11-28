//! Checked application, partial application and environment specialization.
use super::{
    evidence::{callable_lift, dynamic_schema_operation, fit_instance, fun_arg, result_type},
    execution::Evaluation,
    primitives::{operation_arity, witnessed_op},
    Eval,
};
use crate::{
    hir::Span,
    hir_eval::{error, projection, wide, Function, R, V},
    types::Type,
};
use std::{collections::HashMap, rc::Rc};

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
        self.apply_checked(f, vec![arg], Some(vec![input]), Some(output), span)
    }

    /// A pure stream callback cannot install bindings into an older frame.
    /// If the checked accumulator cannot carry a closure or action, it also
    /// cannot keep a newly created frame alive after the callback returns.
    pub(in crate::hir_eval) fn stream_frame_scope(
        &mut self,
        accumulator: &Type,
        run: impl FnOnce(&mut Self) -> R<V>,
    ) -> R<V> {
        let mark = self.frames.len();
        let result = run(self);
        let can_escape = accumulator
            .find_map(|ty| {
                (matches!(
                    ty,
                    Type::Fun(..) | Type::Action(_) | Type::Nominal(_) | Type::Var(_)
                ) || matches!(ty, Type::Applied(..) if ty.array_element().is_none()))
                .then_some(())
            })
            .is_some();
        if result.is_ok() && !can_escape {
            self.frames.truncate(mark);
        }
        result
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
        let residual = Type::Fun(Box::new(b.1.clone()), Box::new(out.clone()));
        let partial = self.apply_unary(f.clone(), a.0, a.1.clone(), residual, span)?;
        self.apply_unary(partial, b.0, b.1.clone(), out.clone(), span)
    }

    pub(in crate::hir_eval) fn apply_checked(
        &mut self,
        f: V,
        args: Vec<V>,
        supplied_types: Option<Vec<Type>>,
        out_type: Option<Type>,
        span: Span,
    ) -> R<V> {
        match self.prepare_apply(f, args, supplied_types, out_type, span, None)? {
            Evaluation::Value(value) => Ok(value),
            Evaluation::Next(body, scope) | Evaluation::Guarded(body, scope) => {
                self.eval(body, scope)
            }
        }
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
        // Native operations may synchronously invoke arbitrary user code
        // again. Do not retain an unbounded chain of native stack frames.
        if frame_mark.is_none() && (self.depth > 1 || self.effects > 1) {
            self.check_native_bridge(span)?;
        }
        let V::Fun(f) = f else {
            return Err(error(span, "expected a callable function value"));
        };
        let mut f = Rc::unwrap_or_clone(f);
        let n = f.bound.len();
        let sig = match &f.code {
            Function::User { declared, .. } | Function::Core(_, declared, _) => Some(declared),
            Function::Projection(_) | Function::Constructor(..) => None,
        };
        let suggested = f.instance.as_ref();
        let out = out_type.or_else(|| suggested.map(|sig| result_type(sig, args.len()).clone()));
        for (i, actual) in supplied_types
            .unwrap_or_else(|| vec![Type::Var(u32::MAX); args.len()])
            .into_iter()
            .enumerate()
        {
            // A contextual formal expectation can be more informative than a
            // polymorphic call's supplied expression (e.g., a higher-order ref).
            let expected = suggested
                .and_then(|sig| fun_arg(sig, i))
                .or_else(|| sig.and_then(|sig| fun_arg(sig, n + i)));
            let t = if matches!(actual, Type::Var(_)) {
                expected.cloned().unwrap_or(actual)
            } else {
                actual
            };
            f.bound_types.push(t);
        }
        f.bound.extend(args);
        let arity = match &f.code {
            Function::User { formals, .. } => formals.len(),
            Function::Core(op, ..) => operation_arity(*op, span)?,
            Function::Projection(_) => 1,
            Function::Constructor(_, arity) => *arity,
        };
        if f.bound.len() < arity {
            f.instance = out;
            return Ok(Evaluation::Value(V::Fun(Rc::new(f))));
        }
        if f.bound.len() > arity {
            return Err(error(span, "too many arguments for function"));
        }
        match f.code {
            Function::User {
                formals,
                body,
                env,
                declared,
                ..
            } => {
                let mut substs = HashMap::new();
                let mut row_substs = HashMap::new();
                for (i, arg) in f.bound_types.iter().enumerate() {
                    if let Some(p) = fun_arg(&declared, i) {
                        fit_instance(p, arg, &mut substs, &mut row_substs);
                    }
                }
                if let Some(out) = out.as_ref() {
                    fit_instance(
                        result_type(&declared, arity),
                        out,
                        &mut substs,
                        &mut row_substs,
                    );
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
                    self.frames.reclaim_scalar_tail(*mark, env, &f.bound_types);
                    guarded |= f.bound_types.iter().any(may_carry_recursive_value);
                }
                let scope = self.frame(env, span)?;
                if !substs.is_empty() || !row_substs.is_empty() {
                    self.frames[scope].substs = substs;
                    self.frames[scope].row_substs =
                        (!row_substs.is_empty()).then(|| Box::new(row_substs));
                    self.frames[scope].type_scope = Some(scope);
                }
                for (s, v) in formals.iter().zip(f.bound) {
                    self.put(scope, *s, v)
                }
                Ok(if guarded {
                    Evaluation::Guarded(body, scope)
                } else {
                    Evaluation::Next(body, scope)
                })
            }
            Function::Core(op, ty, schema) => {
                let out = out.as_ref().unwrap_or_else(|| result_type(&ty, arity));
                let value = if let Some(op) = witnessed_op(op) {
                    self.witnessed_core(op, f.bound, &f.bound_types, out, schema.as_ref(), span)?
                } else {
                    let mode = callable_lift(op, &f.bound_types).map_err(|m| error(span, m))?;
                    let instance_schema = if dynamic_schema_operation(op) {
                        self.p.instance_schema(out).or(schema)
                    } else {
                        schema
                    };
                    self.core(op, f.bound, out, instance_schema.as_ref(), mode, span)?
                };
                wide::guard_embedded(value)
                    .map(Evaluation::Value)
                    .map_err(|m| error(span, m))
            }
            Function::Constructor(id, _) => {
                self.make_variant(id, f.bound, span).map(Evaluation::Value)
            }
            Function::Projection(field) => {
                projection(&field, f.bound.pop().expect("checked arity"), span)
                    .map(Evaluation::Value)
            }
        }
    }
}

// Structurally finite collections of scalars have bounded value nesting,
// independent of array/sequence length. Opaque nominals, functions, actions
// and open rows may grow recursive structure on each iteration. Keep their
// transitions checked without re-entering Rust evaluation recursively.
fn may_carry_recursive_value(ty: &Type) -> bool {
    ty.find_map(|node| {
        (matches!(
            node,
            Type::Nominal(_) | Type::Fun(..) | Type::Action(_) | Type::Var(_)
        ) || matches!(node, Type::Applied(..) if node.array_element().is_none())
            || matches!(node, Type::Record(row) if row.tail.is_some()))
        .then_some(())
    })
    .is_some()
}
