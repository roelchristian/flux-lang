//! Contextual inference for native optional and result combinators.
use super::super::{b, f, o, p, result, s, Engine, Env, R};
use crate::parser::Expr;
use crate::types::{Prim, Type};

impl Engine<'_> {
    /// A sequence result is ambiguous: both sequences and tables map to it.
    /// The other supported result constructors each uniquely identify an
    /// input constructor, but not necessarily its payload.
    pub(in crate::infer) fn map_container_hint(&mut self, want: Option<&Type>) -> Option<Type> {
        match want.map(|ty| self.cx.resolve(ty))? {
            Type::Optional(_) => Some(o(self.cx.fresh())),
            Type::Result(_, err) => Some(result(self.cx.fresh(), *err)),
            Type::Dict(key, _) => Some(Type::Dict(key, b(self.cx.fresh()))),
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
        let (source, output) = match input {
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
            Type::Optional(t) | Type::Result(t, _) | Type::Seq(t) | Type::Dict(_, t) => t.as_ref(),
            t => t.array_element().expect("supported mapped output"),
        };
        Some((f(source.clone(), mapped.clone()), output))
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
            "res.collect" => {
                let (item, err) = match result_parts {
                    Some((Type::Seq(item), err)) => (*item, err),
                    _ => fresh_pair(self),
                };
                (
                    s(result(item.clone(), err.clone())),
                    result(s(item), err),
                    None,
                    0,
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
