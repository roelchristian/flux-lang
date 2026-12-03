//! Expression inference in its checked lexical and effect context.
use super::declarations::visit_references;
use super::effects::immediate_raise;
use super::{a, f, function, mono, p, result, s, Engine, Env, Operation, R};
use crate::parser::{Expr, Stmt};
use crate::resolve::SymbolKind;
use crate::types::{NominalId, Prim, Row, Type};
use std::collections::HashMap;

impl Engine<'_> {
    fn lookup(&mut self, env: &Env, expr: &Expr, name: &str) -> R<Type> {
        let sc = self
            .resolver
            .reference(expr)
            .and_then(|id| env.get(&id))
            .ok_or_else(|| self.err(format!("unknown value {name}")))?;
        let (t, cs) = self
            .cx
            .try_instantiate(sc)
            .map_err(|error| self.err(error))?;
        for c in cs {
            self.req(c.class, &c.ty)?;
        }
        Ok(t)
    }

    fn block_body(
        &mut self,
        env: &Env,
        defs: &[Stmt],
        tail: Option<&Expr>,
        want: Option<&Type>,
        effects: bool,
    ) -> R<Type> {
        let mut nested = env.nested();
        self.schema_scopes.push(HashMap::new());
        let checked = (|| {
            self.schema_headers(defs)?;
            self.local_defs(defs, &mut nested, effects)?;
            let terminal = defs.iter().any(|stmt| match stmt {
                Stmt::Def { params, body, .. } if params.is_empty() => {
                    self.result.type_of(body) == Some(&Type::Never)
                }
                Stmt::Effect { body, .. } => self.result.type_of(body) == Some(&Type::Never),
                _ => false,
            });
            let t = if let Some(ex) = tail {
                self.expr(&nested, ex, (!terminal).then_some(want).flatten(), effects)?
            } else {
                p(Prim::Unit)
            };
            Ok(if terminal { Type::Never } else { t })
        })();
        self.schema_scopes.pop();
        checked
    }

    pub(super) fn expr(
        &mut self,
        env: &Env,
        e: &Expr,
        want: Option<&Type>,
        effects: bool,
    ) -> R<Type> {
        let previous_start = self.start;
        let previous_span = self.active.take();
        self.active = self.resolver.span(e);
        if let Some(start) = self.resolver.offset(e) {
            self.start = start;
        }
        let outcome = self.expr_inner(env, e, want, effects).and_then(|ty| {
            // A nested application can settle a monomorphic reference's
            // overloads; its enclosing expression should see that result
            // before committing to any of its own contextual defaults.
            self.settle_relations()?;
            if let Some(error) = self.cx.complexity_error() {
                return Err(self.err(error));
            }
            Ok(ty)
        });
        self.start = previous_start;
        self.active = previous_span;
        outcome
    }

    fn expr_inner(&mut self, env: &Env, e: &Expr, want: Option<&Type>, effects: bool) -> R<Type> {
        use Prim::*;
        let t = match e {
            Expr::Int(n) if self.entry_natural_tail == Some(self.syntax_id(e)) => {
                self.int(*n, Some(&p(N)))?
            }
            Expr::Int(n) => self.int(*n, want)?,
            Expr::Num(_) if self.entry_natural_tail == Some(self.syntax_id(e)) => {
                self.int_signed(false, Some(&p(N)))?
            }
            Expr::Num(raw)
                if raw
                    .trim_start_matches('-')
                    .bytes()
                    .all(|b| b.is_ascii_digit()) =>
            {
                self.int_signed(raw.starts_with('-'), want)?
            }
            Expr::Num(raw) => {
                let k = match raw.as_bytes().last() {
                    Some(b'n') => N,
                    Some(b'z') => Z,
                    Some(b'q') => Q,
                    Some(b'd') => D,
                    Some(b'r') => R,
                    _ if raw.contains('.') => Q,
                    _ => Z,
                };
                if k == N && raw.starts_with('-') {
                    return Err(self.err("negative natural literal"));
                }
                if matches!(k, N | Z) && raw.contains('.') {
                    return Err(self.err("integral suffix on a fraction"));
                }
                p(k)
            }
            Expr::Str(_) => p(S),
            Expr::Char(_) => p(C),
            Expr::Bool(_) => p(B),
            Expr::Unit => p(Unit),
            Expr::Name(n) => match self.constructor_type(e) {
                Some(t) => t,
                None => self.lookup(env, e, n)?,
            },
            Expr::Ref(n) => {
                if let Some(t) = self.constructor_type(e) {
                    t
                } else if self
                    .resolver
                    .reference(e)
                    .is_some_and(|id| self.resolver.symbol(id).kind != SymbolKind::External)
                {
                    self.lookup(env, e, n)?
                } else {
                    self.builtin_ref(n, want)?
                }
            }
            Expr::Tuple(es) => {
                let target = want.map(|t| self.resolve(t)).transpose()?;
                let xs = match &target {
                    Some(Type::Tuple(xs)) if xs.len() == es.len() => Some(xs),
                    _ => None,
                };
                let mut ts = Vec::new();
                let mut nodes = 1;
                for (i, x) in es.iter().enumerate() {
                    let ty = self.expr(env, x, xs.map(|ts| &ts[i]), effects)?;
                    self.cx
                        .admit_type_member(&ty, &mut nodes)
                        .map_err(|error| self.err(error))?;
                    ts.push(ty);
                }
                if ts.contains(&Type::Never) {
                    Type::Never
                } else {
                    Type::Tuple(ts)
                }
            }
            Expr::Array(es) => {
                let element = match want.map(|t| self.resolve(t)).transpose()? {
                    Some(Type::Seq(t)) => *t,
                    _ => self.cx.fresh(),
                };
                if es.is_empty() {
                    let end = self.active.as_ref().map_or(self.start, |span| span.end);
                    self.empty_sequences
                        .push((element.clone(), self.start, end));
                }
                let mut bottom = false;
                for e in es {
                    bottom |= self.expr(env, e, Some(&element), effects)? == Type::Never;
                }
                if bottom {
                    Type::Never
                } else {
                    s(element)
                }
            }
            Expr::Dictionary(entries) => {
                let (key_ty, value_ty) = match want.map(|t| self.resolve(t)).transpose()? {
                    Some(Type::Dict(k, v)) => (*k, *v),
                    _ => (self.cx.fresh(), self.cx.fresh()),
                };
                self.req(crate::types::Class::Hash, &key_ty)?;
                let mut bottom = false;
                for (key, value) in entries {
                    bottom |= self.expr(env, key, Some(&key_ty), effects)? == Type::Never;
                    bottom |= self.expr(env, value, Some(&value_ty), effects)? == Type::Never;
                }
                let dict = Type::Dict(Box::new(key_ty), Box::new(value_ty));
                if entries.is_empty() {
                    let end = self.active.as_ref().map_or(self.start, |span| span.end);
                    self.empty_dictionaries
                        .push((dict.clone(), self.start, end));
                }
                if bottom {
                    Type::Never
                } else {
                    dict
                }
            }
            Expr::Record(fs) | Expr::NamedRecord(_, fs) => {
                let (nominal, expected) = if let Expr::NamedRecord(name, _) = e {
                    let id = self
                        .resolver
                        .reference(e)
                        .ok_or_else(|| self.err(format!("missing identity for schema {name}")))?;
                    let (ty, row) = self.record_instance(
                        NominalId {
                            id: id.0,
                            name: name.clone(),
                        },
                        want,
                    )?;
                    (Some(ty), Some(row))
                } else {
                    let row = match want.map(|t| self.resolve(t)).transpose()? {
                        Some(Type::Record(row)) => Some(row),
                        _ => None,
                    };
                    (None, row)
                };
                let mut fields = Vec::new();
                let mut nodes = 1;
                for (n, ex) in fs {
                    if fields.iter().any(|(k, _)| k == n) {
                        return Err(self.err(format!("duplicate field {n}")));
                    }
                    let typ = expected
                        .as_ref()
                        .and_then(|r| r.fields.iter().find(|(name, _)| name == n).map(|(_, t)| t));
                    let ty = self.expr(env, ex, typ, effects)?;
                    self.cx
                        .admit_type_member(&ty, &mut nodes)
                        .map_err(|error| self.err(error))?;
                    fields.push((n.clone(), ty));
                }
                if fields.iter().any(|(_, t)| t == &Type::Never) {
                    Type::Never
                } else if let Some(ty) = nominal {
                    let typ = Type::Record(expected.expect("nominal schema"));
                    self.unify(&Type::Record(Row { fields, tail: None }), &typ)?;
                    ty
                } else {
                    Type::Record(Row { fields, tail: None })
                }
            }
            Expr::Cases(cases, alt) => {
                let t = want.cloned().unwrap_or_else(|| self.cx.fresh());
                let mut normal = false;
                let mut reachable = true;
                for (cond, body) in cases {
                    let c = self.expr(env, cond, Some(&p(B)), effects)?;
                    if c == Type::Never {
                        reachable = false;
                    }
                    let ty = self.expr(env, body, Some(&t), effects)?;
                    if reachable && ty != Type::Never {
                        normal = true;
                    }
                }
                let other = self.expr(env, alt, Some(&t), effects)?;
                if normal || (reachable && other != Type::Never) {
                    t
                } else {
                    Type::Never
                }
            }
            Expr::Lambda(ps, body) | Expr::TypedLambda(ps, _, body) => {
                let anns = match e {
                    Expr::TypedLambda(_, ts, _) => ts.as_slice(),
                    _ => &[],
                };
                let sig = self.signature(ps, anns, None, false)?;
                let t = function(sig.args.iter().cloned(), sig.out.clone());
                if let Some(w) = want {
                    self.unify(&t, w)?;
                }
                let mut nested = env.nested();
                let ids = self.resolver.lambda_parameters(e);
                if ids.len() != sig.args.len() {
                    return Err(self.err("missing lambda parameter symbols"));
                }
                for (&id, t) in ids.iter().zip(sig.args) {
                    self.bind(&mut nested, id, mono(t));
                }
                self.reset_boundary(|this| this.expr(&nested, body, Some(&sig.out), false))?;
                t
            }
            // This block is administrative: the join operands remain in
            // the authored action boundary, unlike a written pure block.
            Expr::Block(defs, tail) => self.block_body(
                env,
                defs,
                tail.as_deref(),
                want,
                effects && crate::parser::is_same_key_scope(defs),
            )?,
            Expr::Action(defs, tail) => {
                let expected = match want.map(|x| self.resolve(x)).transpose()? {
                    Some(Type::Action(t)) => Some(*t),
                    _ => None,
                };
                a(self.reset_boundary(|this| {
                    this.block_body(env, defs, tail.as_deref(), expected.as_ref(), true)
                })?)
            }
            Expr::Fallible(defs, tail) | Expr::FallibleActionBody(defs, tail) => {
                self.saw_result = true;
                let (ok, err) = match want.map(|x| self.resolve(x)).transpose()? {
                    Some(Type::Result(ok, err)) => (*ok, *err),
                    _ => (self.cx.fresh(), self.cx.fresh()),
                };
                let id = self.syntax_id(e);
                self.result.boundaries.insert(id, id);
                self.boundaries.push((id, err.clone(), false));
                let output = self.block_body(env, defs, tail.as_deref(), Some(&ok), effects);
                let (_, _, used) = self.boundaries.pop().expect("active fallible boundary");
                let output = output?;
                if output != Type::Never {
                    self.unify(&ok, &output)?;
                } else if self.entry_boundary == Some(id)
                    && matches!(self.resolve(&ok)?, Type::Var(_))
                {
                    // A top-level boundary with no successful control-flow
                    // path has a trivially valid unit process success type.
                    self.unify(&ok, &p(Unit))?;
                }
                if matches!(e, Expr::FallibleActionBody(..))
                    && !used
                    && matches!(self.resolve(&err)?, Type::Var(_))
                {
                    self.combined_error_defaults.push(err.clone());
                }
                result(ok, err)
            }
            Expr::Raise(value) => {
                let err = self.at_boundary(e)?;
                let old = self.raise_payload.replace(self.syntax_id(value));
                let typed = self.expr(env, value, Some(&err), effects);
                self.raise_payload = old;
                typed?;
                self.raised_error_types.push(err);
                Type::Never
            }
            Expr::Propagate(value) => {
                let err = self.at_boundary(e)?;
                let ok = want.cloned().unwrap_or_else(|| self.cx.fresh());
                if self.expr(env, value, Some(&result(ok.clone(), err)), effects)? == Type::Never {
                    Type::Never
                } else {
                    ok
                }
            }
            Expr::AutoPropagate(value) => {
                let executed = self.expr(env, value, None, effects)?;
                match self.resolve(&executed)? {
                    Type::Never => Type::Never,
                    Type::Prim(Unit) => p(Unit),
                    Type::Result(ok, err) => {
                        if self.unify(&ok, &p(Unit)).is_err() {
                            return Err(self.err(
                                "standalone execution has a non-unit success value; bind or explicitly handle its result",
                            ));
                        }
                        let expected = self.at_boundary(e)?;
                        self.unify(&err, &expected)?;
                        p(Unit)
                    }
                    _ => return Err(self.err(
                        "standalone execution must produce unit or a unit result; bind or explicitly handle its value",
                    )),
                }
            }
            Expr::Match(value, cases) => self.match_expr(env, value, cases, want, effects)?,
            Expr::Recover(value, cases) => {
                self.saw_result = true;
                self.recover(env, value, cases, want, effects)?
            }
            Expr::Pipeline(stages) => {
                let Some((head, tail)) = stages.split_first() else {
                    return Err(self.err("empty pipeline"));
                };
                let mut t = self.expr(
                    env,
                    head,
                    if tail.is_empty() { want } else { None },
                    effects,
                )?;
                let mut nested = env.nested();
                let mut prev = head;
                let mut terminal = t == Type::Never;
                for (i, ex) in tail.iter().enumerate() {
                    let possibly_result = matches!(
                        self.resolve(&t)?,
                        Type::Result(..) | Type::ApplyCtor(..) | Type::Var(_)
                    );
                    let id = self
                        .resolver
                        .placeholder(ex)
                        .ok_or_else(|| self.err("missing pipeline stage symbol"))?;
                    let mut used = !possibly_result;
                    if possibly_result {
                        visit_references(ex, self.resolver, |found| used |= found == id);
                    }
                    if !used {
                        let at = self.resolver.offset(prev).unwrap_or(self.start);
                        let span = self.resolver.span(prev).unwrap_or(at..at);
                        self.discarded_results
                            .push((t.clone(), span.start, span.end));
                    }
                    nested.insert(id, mono(t.clone()));
                    t = self.expr(
                        &nested,
                        ex,
                        if !terminal && i + 1 == tail.len() {
                            want
                        } else {
                            None
                        },
                        effects,
                    )?;
                    terminal |= t == Type::Never;
                    prev = ex;
                }
                if terminal {
                    Type::Never
                } else {
                    t
                }
            }
            Expr::Call(n, args) => {
                if let Some(callee) = self.constructor_type(e) {
                    self.result
                        .callees
                        .insert(self.syntax_id(e), callee.clone());
                    self.apply(env, callee, args, want, effects)?
                } else if self
                    .resolver
                    .reference(e)
                    .is_some_and(|id| self.resolver.symbol(id).kind != SymbolKind::External)
                {
                    let callee = self.lookup(env, e, n)?;
                    self.result
                        .callees
                        .insert(self.syntax_id(e), callee.clone());
                    let signature = if self.lifting_result_possible(want)? {
                        self.scalar_signature(&self.resolve(&callee)?, args.len())
                    } else {
                        None
                    };
                    if let Some((inputs, output)) = signature {
                        self.scalar_application(env, e, args, (&inputs, output), effects)?
                    } else {
                        self.apply(env, callee, args, want, effects)?
                    }
                } else {
                    self.builtin_call(env, e, n, args, want, effects)?
                }
            }
        };
        self.cx.admit_type(&t).map_err(|error| self.err(error))?;
        if let Some(w) = want {
            if t != Type::Never {
                if self.raise_payload == Some(self.syntax_id(e)) {
                    let target = self.resolve(w)?;
                    let actual = self.resolve(&t)?;
                    if target != actual
                        && self.free_vars(&target).is_empty()
                        && self.free_vars(&actual).is_empty()
                    {
                        return Err(self.incompatible(&actual, &target));
                    }
                }
                self.unify(&t, w)?;
            }
        }
        self.result.expressions.insert(self.syntax_id(e), t.clone());
        Ok(t)
    }

    pub(super) fn lifting_result_possible(&self, want: Option<&Type>) -> R<bool> {
        let Some(want) = want else {
            return Ok(true);
        };
        let want = self.resolve(want)?;
        Ok(matches!(&want, Type::Var(_) | Type::Seq(_)) || want.array_element().is_some())
    }

    fn scalar_signature(&self, ty: &Type, arity: usize) -> Option<(Vec<Type>, Type)> {
        let is_scalar = |ty: &Type| match ty {
            Type::Prim(_) => true,
            Type::Var(_) => self.cx.has_numeric_obligation(ty),
            _ => false,
        };
        if arity == 0 {
            return None;
        }
        let mut inputs = Vec::with_capacity(arity);
        let mut rest = ty;
        for _ in 0..arity {
            let Type::Fun(input, tail) = rest else {
                return None;
            };
            if !is_scalar(input) {
                return None;
            }
            inputs.push((**input).clone());
            rest = tail;
        }
        is_scalar(rest).then(|| (inputs, rest.clone()))
    }

    // Preserve the original contextual operand types where the lexical
    // expression already proves a scalar result. This matters for calls
    // such as cx.make (/ 1 2) 0r: the real context selects real division.
    // The parser already bounds expression nesting; this proof never
    // changes the AST, inference state, or authored evaluation order.
    pub(super) fn scalar_operand(&self, env: &Env, operand: &Expr) -> bool {
        let binding = || self.resolver.reference(operand).and_then(|id| env.get(&id));
        match operand {
            Expr::Int(_)
            | Expr::Num(_)
            | Expr::Str(_)
            | Expr::Bool(_)
            | Expr::Char(_)
            | Expr::Unit => true,
            Expr::Name(_) => binding()
                .and_then(|scheme| self.resolve_hint(&scheme.ty))
                .is_some_and(|ty| matches!(ty, Type::Prim(_))),
            Expr::Call(name, args) => {
                if self
                    .resolver
                    .reference(operand)
                    .is_some_and(|id| self.resolver.symbol(id).kind == SymbolKind::External)
                {
                    let preserves_scalar_shape =
                        crate::builtins::lookup(name).is_some_and(|spec| {
                            spec.shape == crate::builtins::Shape::Elementwise
                                || spec.algebra_signature().is_some_and(|sig| sig.complex())
                        });
                    preserves_scalar_shape && args.iter().all(|arg| self.scalar_operand(env, arg))
                } else {
                    binding().is_some_and(|scheme| {
                        let mut result = &scheme.ty;
                        let mut collection_input = false;
                        for _ in args {
                            let Type::Fun(input, tail) = result else {
                                return false;
                            };
                            collection_input |= matches!(input.as_ref(), Type::Seq(_))
                                || input.array_element().is_some();
                            result = tail;
                        }
                        let result_scalar = matches!(result, Type::Prim(_))
                            || (matches!(result, Type::Var(_))
                                && scheme.constraints.iter().any(|c| {
                                    c.ty == *result && c.class.entails(crate::types::Class::Num)
                                }));
                        if result_scalar {
                            return collection_input
                                || args.iter().all(|arg| self.scalar_operand(env, arg));
                        }
                        // In a generic identity-like signature, a result
                        // variable shared with a scalar argument also proves
                        // scalar shape, without guessing unbound generics.
                        if !matches!(result, Type::Var(_)) {
                            return false;
                        }
                        let mut signature = &scheme.ty;
                        args.iter().any(|arg| {
                            let Type::Fun(input, tail) = signature else {
                                return false;
                            };
                            signature = tail;
                            input.as_ref() == result && self.scalar_operand(env, arg)
                        })
                    })
                }
            }
            Expr::Cases(branches, otherwise) => {
                branches
                    .iter()
                    .all(|(_, body)| self.scalar_operand(env, body))
                    && self.scalar_operand(env, otherwise)
            }
            Expr::Match(_, arms) => arms.iter().all(|arm| self.scalar_operand(env, &arm.body)),
            Expr::Block(_, Some(tail)) => self.scalar_operand(env, tail),
            _ => false,
        }
    }

    /// Check one saturated direct application. Numeric qualifications, as
    /// well as primitive types, are proof of a scalar slot. Other generics
    /// and collection consumers retain ordinary application semantics.
    pub(super) fn scalar_application(
        &mut self,
        env: &Env,
        call: &Expr,
        args: &[Expr],
        (formals, output): (&[Type], Type),
        effects: bool,
    ) -> R<Type> {
        let mut sequence = false;
        let mut dense = false;
        let mut bottom = false;
        for (operand, formal) in args.iter().zip(formals) {
            // Give literals their scalar or one-container context, including
            // empty inputs. Discover the kind of computed operands by checking
            // that occurrence once, without speculatively rechecking it.
            let hint = match operand {
                Expr::Array(_) => Some(s(formal.clone())),
                Expr::Call(name, _)
                    if crate::builtins::lookup(name).and_then(|b| b.op)
                        == Some(crate::hir::CoreOp::ArrayForm)
                        && self.resolver.reference(operand).is_some_and(|id| {
                            self.resolver.symbol(id).kind == SymbolKind::External
                        }) =>
                {
                    Some(Type::dense_array(formal.clone()))
                }
                _ if self.scalar_operand(env, operand) => Some(formal.clone()),
                _ => None,
            };
            let actual = self.expr(env, operand, hint.as_ref(), effects)?;
            let actual = self.resolve(&actual)?;
            let item = match &actual {
                Type::Never => {
                    bottom = true;
                    continue;
                }
                Type::Seq(item) => {
                    sequence = true;
                    item.as_ref()
                }
                ty if ty.array_element().is_some() => {
                    dense = true;
                    ty.array_element().expect("known dense input")
                }
                ty => ty,
            };
            self.unify(formal, item)?;
        }
        if sequence && dense {
            return Err(self.err("scalar lifting cannot mix sequences and dense arrays"));
        }
        if sequence || dense {
            self.result
                .operations
                .insert(self.syntax_id(call), Operation::ScalarLift);
            self.result.callees.insert(
                self.syntax_id(call),
                function(formals.iter().cloned(), output.clone()),
            );
        }
        Ok(if bottom {
            Type::Never
        } else if dense {
            Type::dense_array(output)
        } else if sequence {
            s(output)
        } else {
            output
        })
    }

    fn apply(
        &mut self,
        env: &Env,
        mut callee: Type,
        args: &[Expr],
        want: Option<&Type>,
        effects: bool,
    ) -> R<Type> {
        let mut bottom = false;
        // Check strict operands before the final contextual return type when
        // an argument contains an immediate lexical escape.
        let delay = !self.boundaries.is_empty() && args.iter().any(immediate_raise);
        for (i, ex) in args.iter().enumerate() {
            let arg = self.cx.fresh();
            let out = if !delay && i + 1 == args.len() {
                want.cloned().unwrap_or_else(|| self.cx.fresh())
            } else {
                self.cx.fresh()
            };
            self.unify(&callee, &f(arg.clone(), out.clone()))?;
            bottom |= self.expr(env, ex, Some(&arg), effects)? == Type::Never;
            callee = out;
        }
        Ok(if bottom { Type::Never } else { callee })
    }
}
