//! Contextual inference for native action, optional, result, and sequence combinators.
use super::super::{a, b, f, o, p, result, s, Engine, Env, R};
use crate::core::operation::CoreOp;
use crate::parser::Expr;
use crate::types::{Prim, Type};

impl Engine<'_> {
    /// A sequence result is ambiguous: both sequences and tables map to it.
    /// The other supported result constructors each uniquely identify an
    /// input constructor, but not necessarily its payload.
    pub(in super::super) fn map_container_hint(&mut self, want: Option<&Type>) -> Option<Type> {
        match want.map(|ty| self.cx.resolve(ty))? {
            Type::Optional(_) => Some(o(self.cx.fresh())),
            Type::Action(_) => Some(a(self.cx.fresh())),
            Type::Result(_, err) => Some(result(self.cx.fresh(), *err)),
            Type::Dict(key, _) => Some(Type::Dict(key, b(self.cx.fresh()))),
            t if t.stream_element().is_some() => Some(Type::stream(self.cx.fresh())),
            t if t.array_element().is_some() => Some(Type::dense_array(self.cx.fresh())),
            _ => None,
        }
    }

    /// One signature for direct and first-class mapping. The outer source
    /// constructor chooses the checked overload. The payload can itself be
    /// a container or action; no extra contextual layer is inferred.
    pub(super) fn map_signature(
        &mut self,
        input: &Type,
        want: Option<&Type>,
    ) -> Option<(Type, Type)> {
        let wanted = want.map(|ty| self.cx.resolve(ty));
        if let Some(item) = input.stream_element() {
            let mapped = wanted
                .as_ref()
                .and_then(Type::stream_element)
                .cloned()
                .unwrap_or_else(|| self.cx.fresh());
            return Some((f(item.clone(), mapped.clone()), Type::stream(mapped)));
        }
        let (source, output) = match input {
            Type::Action(item) => {
                let mapped = match wanted {
                    Some(Type::Action(ty)) => *ty,
                    _ => self.cx.fresh(),
                };
                (item.as_ref(), a(mapped))
            }
            Type::Optional(item) => {
                let mapped = match wanted {
                    Some(Type::Optional(ty)) => *ty,
                    _ => self.cx.fresh(),
                };
                (item.as_ref(), o(mapped))
            }
            Type::Result(item, err) => {
                self.saw_result = true;
                let mapped = match wanted {
                    Some(Type::Result(ty, _)) => *ty,
                    _ => self.cx.fresh(),
                };
                (item.as_ref(), result(mapped, err.as_ref().clone()))
            }
            Type::Seq(item) | Type::Table(item) => {
                let mapped = match wanted {
                    Some(Type::Seq(ty)) => *ty,
                    _ => self.cx.fresh(),
                };
                (item.as_ref(), s(mapped))
            }
            Type::Dict(key, item) => {
                let mapped = match wanted {
                    Some(Type::Dict(_, ty)) => ty,
                    _ => b(self.cx.fresh()),
                };
                (item.as_ref(), Type::Dict(key.clone(), mapped))
            }
            t => {
                let item = t.array_element()?;
                let mapped = wanted
                    .as_ref()
                    .and_then(Type::array_element)
                    .cloned()
                    .unwrap_or_else(|| self.cx.fresh());
                (item, Type::dense_array(mapped))
            }
        };
        let mapped = match &output {
            Type::Action(t)
            | Type::Optional(t)
            | Type::Result(t, _)
            | Type::Seq(t)
            | Type::Dict(_, t) => t.as_ref(),
            t => t.array_element().expect("supported mapped output"),
        };
        Some((f(source.clone(), mapped.clone()), output))
    }

    /// Share the rank-one contract between direct calls and instantiation of
    /// first-class references. Expected types only specialize the applicable
    /// context. A nested result remains ordinary action payload data unless
    /// the qualified fallible-action operation explicitly sequences it.
    pub(super) fn context_signature(
        &mut self,
        op: CoreOp,
        want: Option<&Type>,
    ) -> (Vec<Type>, Type) {
        use CoreOp::*;
        let wanted = want.map(|ty| self.cx.resolve(ty));
        let fallible_action = matches!(
            op,
            ActionMapResult | ActionBindResult | ActionTraverseResult
        );
        let (payload, error) = match wanted {
            Some(Type::Action(t)) if fallible_action => match *t {
                Type::Result(ok, err) => (Some(*ok), Some(*err)),
                _ => (None, None),
            },
            Some(Type::Action(t)) if op.action_combinator() => (Some(*t), None),
            Some(Type::Optional(t)) if matches!(op, OptAp | OptBind | OptCollect | OptTraverse) => {
                (Some(*t), None)
            }
            Some(Type::Result(ok, err))
                if matches!(op, ResAp | ResBind | ResTraverse | ResCollect | ResBimap) =>
            {
                (Some(*ok), Some(*err))
            }
            Some(t @ Type::Seq(_)) if matches!(op, SeqAp | SeqBind) => (Some(t), None),
            _ => (None, None),
        };
        let element = if matches!(
            op,
            ActionCollect
                | ActionTraverse
                | ActionTraverseResult
                | OptCollect
                | OptTraverse
                | ResTraverse
                | ResCollect
                | SeqAp
                | SeqBind
        ) {
            match payload {
                Some(Type::Seq(item)) => *item,
                _ => self.cx.fresh(),
            }
        } else {
            payload.unwrap_or_else(|| self.cx.fresh())
        };
        let item = self.cx.fresh();
        match op {
            ActionPure => (vec![element.clone()], a(element)),
            ActionMap => (vec![f(item.clone(), element.clone()), a(item)], a(element)),
            ActionAp => (
                vec![a(f(item.clone(), element.clone())), a(item)],
                a(element),
            ),
            ActionBind => (
                vec![f(item.clone(), a(element.clone())), a(item)],
                a(element),
            ),
            ActionCollect => (vec![s(a(element.clone()))], a(s(element))),
            ActionTraverse => (
                vec![f(item.clone(), a(element.clone())), s(item)],
                a(s(element)),
            ),
            ActionMapResult | ActionBindResult | ActionTraverseResult => {
                self.saw_result = true;
                let error = error.unwrap_or_else(|| self.cx.fresh());
                let mapped = if op == ActionMapResult {
                    element.clone()
                } else {
                    a(result(element.clone(), error.clone()))
                };
                let next = f(item.clone(), mapped);
                let (input, output) = if op == ActionTraverseResult {
                    (s(item), s(element))
                } else {
                    (a(result(item, error.clone())), element)
                };
                (vec![next, input], a(result(output, error)))
            }
            OptAp => (
                vec![o(f(item.clone(), element.clone())), o(item)],
                o(element),
            ),
            OptBind => (
                vec![f(item.clone(), o(element.clone())), o(item)],
                o(element),
            ),
            OptCollect => (vec![s(o(element.clone()))], o(s(element))),
            OptTraverse => (
                vec![f(item.clone(), o(element.clone())), s(item)],
                o(s(element)),
            ),
            ResAp | ResBind | ResTraverse | ResCollect | ResBimap => {
                self.saw_result = true;
                let error = error.unwrap_or_else(|| self.cx.fresh());
                match op {
                    ResAp => (
                        vec![
                            result(f(item.clone(), element.clone()), error.clone()),
                            result(item, error.clone()),
                        ],
                        result(element, error),
                    ),
                    ResBind => (
                        vec![
                            f(item.clone(), result(element.clone(), error.clone())),
                            result(item, error.clone()),
                        ],
                        result(element, error),
                    ),
                    ResCollect => (
                        vec![s(result(element.clone(), error.clone()))],
                        result(s(element), error),
                    ),
                    ResTraverse => (
                        vec![
                            f(item.clone(), result(element.clone(), error.clone())),
                            s(item),
                        ],
                        result(s(element), error),
                    ),
                    ResBimap => {
                        let incoming = self.cx.fresh();
                        (
                            vec![
                                f(item.clone(), element.clone()),
                                f(incoming.clone(), error.clone()),
                                result(item, incoming),
                            ],
                            result(element, error),
                        )
                    }
                    _ => unreachable!(),
                }
            }
            SeqAp => (
                vec![s(f(item.clone(), element.clone())), s(item)],
                s(element),
            ),
            SeqBind => (
                vec![f(item.clone(), s(element.clone())), s(item)],
                s(element),
            ),
            _ => unreachable!("operation with a contextual signature"),
        }
    }

    pub(super) fn context_call(
        &mut self,
        env: &Env,
        op: CoreOp,
        args: &[Expr],
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        let (input, output) = self.context_signature(op, want);
        // Only type-checking order changes; checked HIR preserves written
        // argument evaluation order. Concrete sources help overloaded refs.
        // Honor an explicitly typed callback first when it supplies a better
        // constraint on an otherwise ambiguous source.
        let first_typed = self.known_callee(env, &args[0])
            || matches!(&args[0], Expr::TypedLambda(_, ts, _) if ts.iter().all(Option::is_some));
        let order: &[usize] = match args.len() {
            1 => &[0],
            2 if first_typed => &[0, 1],
            2 => &[1, 0],
            3 => &[2, 0, 1],
            _ => unreachable!("registered contextual arity"),
        };
        let mut bottom = false;
        for &i in order {
            bottom |= self.expr(env, &args[i], Some(&input[i]), effect)? == Type::Never;
        }
        Ok(if bottom { Type::Never } else { output })
    }

    fn unknown_context(&self, op: CoreOp) -> super::super::InferError {
        let name = crate::builtins::for_operation(op)
            .expect("registered contextual alias")
            .canonical;
        self.err(format!("{name} needs a concrete supported context; annotate the result or contextual source, or select a qualified operation"))
    }

    pub(super) fn context_alias_types(
        &mut self,
        op: CoreOp,
        xs: &[Type],
        want: Option<&Type>,
    ) -> R<Type> {
        let first = self.cx.resolve(&xs[0]);
        let second = xs.get(1).map(|ty| self.cx.resolve(ty));
        let wanted = want.map(|ty| self.cx.resolve(ty));
        let target = op
            .context_selector(&first, second.as_ref())
            .and_then(|selector| op.context_identity(selector, wanted.as_ref()))
            .ok_or_else(|| self.unknown_context(op))?;
        let (input, output) = self.context_signature(target, want);
        for (actual, expected) in xs.iter().zip(&input) {
            self.unify(actual, expected)?;
        }
        Ok(output)
    }

    pub(super) fn context_alias_call(
        &mut self,
        env: &Env,
        op: CoreOp,
        args: &[Expr],
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        if let Some(target) = want
            .map(|ty| self.cx.resolve(ty))
            .and_then(|ty| op.context_identity(&ty, None))
        {
            return self.context_call(env, target, args, want, effect);
        }
        if op == CoreOp::ContextCollect {
            let input = self.expr(env, &args[0], None, effect)?;
            return if input == Type::Never {
                Ok(Type::Never)
            } else {
                self.context_alias_types(op, &[input], want)
            };
        }
        if op == CoreOp::ContextTraverse {
            // Supply input evidence before examining the callback's returned context.
            let element = self.cx.fresh();
            let output = self.cx.fresh();
            let source = self.expr(env, &args[1], Some(&s(element.clone())), effect)?;
            let callback = self.expr(env, &args[0], Some(&f(element, output)), effect)?;
            if source == Type::Never || callback == Type::Never {
                return Ok(Type::Never);
            }
            return self.context_alias_types(op, &[callback, source], want);
        }
        let source = self.expr(env, &args[1], None, effect)?;
        if source == Type::Never {
            self.expr(env, &args[0], None, effect)?;
            return Ok(Type::Never);
        }
        let source = self.cx.resolve(&source);
        if matches!(source, Type::Var(_)) {
            let expected = if op == CoreOp::ContextBind {
                Some(f(self.cx.fresh(), self.cx.fresh()))
            } else {
                None
            };
            let first = self.expr(env, &args[0], expected.as_ref(), effect)?;
            if first == Type::Never {
                return Ok(Type::Never);
            }
            return self.context_alias_types(op, &[first, source], want);
        }
        let target = op
            .context_identity(&source, None)
            .ok_or_else(|| self.unknown_context(op))?;
        let (input, output) = self.context_signature(target, want);
        self.unify(&source, &input[1])?;
        if self.expr(env, &args[0], Some(&input[0]), effect)? == Type::Never {
            Ok(Type::Never)
        } else {
            Ok(output)
        }
    }

    pub(super) fn result_constructor(&mut self, op: &str, want: Option<&Type>) -> (Type, Type) {
        let (ok, err) = match want.map(|ty| self.cx.resolve(ty)) {
            Some(Type::Result(ok, err)) => (*ok, *err),
            _ => (self.cx.fresh(), self.cx.fresh()),
        };
        let payload = if op == "^1" { ok.clone() } else { err.clone() };
        (payload, result(ok, err))
    }

    pub(super) fn native_combinator(
        &mut self,
        env: &Env,
        op: &str,
        args: &[Expr],
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        use Prim::*;
        let wanted = want.map(|w| self.cx.resolve(w));
        let result_parts = match &wanted {
            Some(Type::Result(ok, err)) => Some((ok.as_ref().clone(), err.as_ref().clone())),
            _ => None,
        };
        let optional_part = match &wanted {
            Some(Type::Optional(t)) => Some(t.as_ref().clone()),
            _ => None,
        };
        let fresh_pair = |this: &mut Self| (this.cx.fresh(), this.cx.fresh());
        let (input, output, callback, which) = match op {
            "^0" | "^1" => {
                let (payload, wrapped) = self.result_constructor(op, want);
                (payload, wrapped, None, 0)
            }
            "opt.map" | "opt.bind" => {
                let item = self.cx.fresh();
                let value = optional_part.unwrap_or_else(|| self.cx.fresh());
                let mapped = if op == "opt.bind" {
                    o(value.clone())
                } else {
                    value.clone()
                };
                (o(item.clone()), o(value), Some(f(item, mapped)), 1)
            }
            "opt.result" => {
                let (ok, err) = result_parts.unwrap_or_else(|| fresh_pair(self));
                let er = self.expr(env, &args[0], Some(&err), effect)?;
                let value = self.expr(env, &args[1], Some(&o(ok.clone())), effect)?;
                return Ok(if er == Type::Never || value == Type::Never {
                    Type::Never
                } else {
                    result(ok, err)
                });
            }
            "res.map" | "res.bind" => {
                let (mapped, err) = result_parts.unwrap_or_else(|| fresh_pair(self));
                let item = self.cx.fresh();
                let output = result(mapped.clone(), err.clone());
                let callback = if op == "res.bind" {
                    output.clone()
                } else {
                    mapped
                };
                (
                    result(item.clone(), err),
                    output,
                    Some(f(item, callback)),
                    1,
                )
            }
            "res.maperr" => {
                let (item, mapped) = result_parts.unwrap_or_else(|| fresh_pair(self));
                let err = self.cx.fresh();
                (
                    result(item.clone(), err.clone()),
                    result(item, mapped.clone()),
                    Some(f(err, mapped)),
                    1,
                )
            }
            "res.partition" => {
                let (item, err) = match wanted {
                    Some(Type::Tuple(parts)) => match parts.as_slice() {
                        [Type::Seq(a), Type::Seq(e)] => (a.as_ref().clone(), e.as_ref().clone()),
                        _ => fresh_pair(self),
                    },
                    _ => fresh_pair(self),
                };
                (
                    s(result(item.clone(), err.clone())),
                    Type::Tuple(vec![s(item), s(err)]),
                    None,
                    0,
                )
            }
            "res.ok" => {
                let (item, err) = fresh_pair(self);
                (result(item, err), p(B), None, 0)
            }
            "res.optional" => {
                let item = optional_part.unwrap_or_else(|| self.cx.fresh());
                let err = self.cx.fresh();
                (result(item.clone(), err), o(item), None, 0)
            }
            _ => unreachable!(),
        };
        let callback_first = callback.is_some()
            && (self.known_callee(env, &args[0])
                || matches!(&args[0],Expr::TypedLambda(_,ts,_) if ts.iter().all(Option::is_some)));
        let mut bottom = false;
        if callback_first {
            bottom |= self.expr(env, &args[0], callback.as_ref(), effect)? == Type::Never;
        }
        bottom |= self.expr(env, &args[which], Some(&input), effect)? == Type::Never;
        if callback.is_some() && !callback_first {
            bottom |= self.expr(env, &args[0], callback.as_ref(), effect)? == Type::Never;
        }
        Ok(if bottom { Type::Never } else { output })
    }
}
