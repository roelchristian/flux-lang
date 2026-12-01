//! Binding generalisation, local dependencies, and declaration groups.
use super::{function, mono, p, AnnotationVariable, Engine, Env, Operation, Signature, R};
use crate::parser::{Expr, Stmt};
use crate::resolve::{strongly_connected_components, Resolution, SymbolId, SymbolKind};
use crate::types::{Class, Constraint, Prim, Scheme, Type};
use std::collections::{BTreeSet, HashMap};

fn syntactic_value(e: &Expr) -> bool {
    match e {
        Expr::Int(_)
        | Expr::Num(_)
        | Expr::Str(_)
        | Expr::Char(_)
        | Expr::Bool(_)
        | Expr::Unit
        | Expr::Name(_)
        | Expr::Ref(_)
        | Expr::Lambda(..)
        | Expr::TypedLambda(..) => true,
        Expr::Tuple(es) | Expr::Array(es) => es.iter().all(syntactic_value),
        Expr::Dictionary(entries) => entries
            .iter()
            .all(|(k, v)| syntactic_value(k) && syntactic_value(v)),
        Expr::Record(fs) | Expr::NamedRecord(_, fs) => fs.iter().all(|(_, x)| syntactic_value(x)),
        // A generalized tacit block is a closure only after all eager
        // captures are initialized. Do not generalize expansive captures.
        Expr::Block(defs, Some(tail)) if !defs.is_empty() => {
            defs.iter().all(|stmt| {
                crate::parser::is_capture(stmt)
                    && stmt
                        .body_and_arity()
                        .is_some_and(|(body, _)| syntactic_value(body))
            }) && syntactic_value(tail)
        }
        _ => crate::parser::combinator_operands(e)
            .is_some_and(|operands| operands.iter().all(syntactic_value)),
    }
}
pub(super) fn visit_references(e: &Expr, res: &Resolution, mut visit: impl FnMut(SymbolId)) {
    let mut pending = vec![e];
    while let Some(expr) = pending.pop() {
        if let Some(id) = res.reference(expr) {
            visit(id);
        }
        // Include latent captures for typing, not merely eagerly visited
        // branches. Runtime initialization is checked independently.
        expr.for_each_child(|child| pending.push(child));
    }
}

struct Member<'a> {
    stmt: &'a Stmt,
    symbol: Option<SymbolId>,
    signature: Option<Signature>,
    ty: Type,
    generalize: bool,
}

impl Engine<'_> {
    pub(super) fn bind(&mut self, env: &mut Env, id: SymbolId, scheme: Scheme) {
        env.insert(id, scheme.clone());
        self.result.bindings.insert(id, scheme);
    }

    fn body(&mut self, env: &mut Env, stmt: &Stmt, sig: &Signature, effect: bool) -> R<()> {
        let Stmt::Def {
            name,
            params,
            body,
            start,
            ..
        } = stmt
        else {
            unreachable!()
        };
        self.start = *start;
        let checked = if params.is_empty() {
            self.expr(env, body, Some(&sig.out), effect)
        } else {
            let ids = self.resolver.parameters(stmt);
            if ids.len() != sig.args.len() {
                return Err(self.err("missing callable parameter symbols"));
            }
            // Parameter symbols are unique. Use scoped temporary entries
            // rather than copying every earlier scheme for each callable.
            for (&id, t) in ids.iter().zip(&sig.args) {
                self.bind(env, id, mono(t.clone()));
            }
            let checked = self.reset_boundary(|this| this.expr(env, body, Some(&sig.out), false));
            for id in ids {
                env.remove(id);
            }
            checked
        };
        checked.map_err(|mut e| {
            e.message = format!("{name}: {}", e.message);
            e
        })?;
        Ok(())
    }

    fn finish_signature(&mut self, sig: &Signature, outer: &Env) -> R<()> {
        if sig.explicit.is_empty() {
            return Ok(());
        }
        let ids = sig
            .explicit
            .values()
            .copied()
            .map(AnnotationVariable::id)
            .collect::<Vec<_>>();
        let outer_types = outer.values().cloned().collect::<Vec<_>>();
        if self
            .cx
            .try_rigid_escapes(&ids, &outer_types)
            .map_err(|error| self.err(error))?
        {
            return Err(
                self.err("a quantified signature variable escapes into a captured outer binding")
            );
        }
        for c in self.cx.constraints() {
            let t = self.resolve(&c.ty)?;
            if self.free_vars(&t).iter().any(|id| ids.contains(id))
                && !sig.qualifiers.iter().any(|q| {
                    q.class.entails(c.class) && self.resolve_hint(&q.ty).as_ref() == Some(&t)
                })
            {
                // Inference is restricted to contextual obligations on the
                // signature's own quantified constructor heads. The
                // pending obligation remains in the checked principal
                // scheme and is resolved normally at every call site.
                if sig.infer_contextual
                    && c.class.contextual().is_some()
                    && sig.explicit.values().any(|variable| match variable {
                        AnnotationVariable::Constructor(id) => {
                            t == Class::constructor_obligation(*id)
                        }
                        _ => false,
                    })
                {
                    continue;
                }
                let name = sig
                    .explicit
                    .iter()
                    .find_map(|(name, declared)| {
                        (t.variable_id() == Some(declared.id())).then_some(name.as_str())
                    })
                    .map(str::to_owned)
                    .unwrap_or_else(|| t.to_string());
                return Err(self.err(format!("annotated signature lacks {} {name}", c.class)));
            }
        }
        for id in ids {
            self.cx.unmark_rigid(id)
        }
        Ok(())
    }

    fn def_signature(&mut self, stmt: &Stmt) -> R<Signature> {
        let Stmt::Def {
            params,
            param_types,
            result_type,
            body,
            start,
            ..
        } = stmt
        else {
            unreachable!()
        };
        self.start = *start;
        let root_effect_contract = self
            .resolver
            .declaration(stmt)
            .is_some_and(|id| self.result.effect_contracts.contains_key(&id));
        let mut sig = self.signature(
            params,
            param_types,
            result_type.as_ref(),
            root_effect_contract,
        )?;
        // Checking a polymorphic annotation against rigid variables and then
        // storing it as a monotype would silently specialize that annotation.
        if params.is_empty() && !sig.explicit.is_empty() && !syntactic_value(body) {
            return Err(self.err(
                "the value restriction does not allow a quantified signature on an expansive binding",
            ));
        }
        if let Some(qs) = self.qualifiers.get(start) {
            sig.infer_contextual = qs.is_empty();
            for (c, v) in qs {
                let class = Class::parse(c)
                    .ok_or_else(|| self.err(format!("unknown type constraint {c}")))?;
                let declared = *sig.explicit.get(v).ok_or_else(|| {
                    self.err(format!("constraint variable {v} is not in the signature"))
                })?;
                let ty = match (class.contextual().is_some(), declared) {
                    (true, AnnotationVariable::Constructor(id)) => {
                        Class::constructor_obligation(id)
                    }
                    (false, AnnotationVariable::Type(id)) => Type::Var(id),
                    (constructor, declared) => {
                        let kind = match declared {
                            AnnotationVariable::Row(_) => "row kind",
                            AnnotationVariable::Constructor(_) => "unary constructor kind",
                            AnnotationVariable::Type(_) => "ordinary type kind",
                        };
                        let expected = if constructor {
                            "a unary constructor variable"
                        } else {
                            "an ordinary type variable"
                        };
                        return Err(self.err(format!(
                            "class qualifier {c} expects {expected}; {v} has {kind}"
                        )));
                    }
                };
                sig.qualifiers.push(Constraint { class, ty });
            }
        }
        // An inferred registered Traverse still declares the independent
        // ordered-effect contract of its role, even when its implementation
        // happens to use only a weaker operation such as contextual map.
        if sig.infer_contextual
            && self.resolver.declaration(stmt).is_some_and(|symbol| {
                self.result
                    .contextual_methods
                    .iter()
                    .any(|((_, role), method)| {
                        *role == crate::core::operation::ContextMethod::Traverse
                            && *method == symbol
                    })
            })
        {
            let Type::ApplyCtor(head, _) = sig.out else {
                return Err(self.err(
                    "registered traversal must return its independently quantified ordered effect",
                ));
            };
            sig.qualifiers.push(Constraint {
                class: Class::TraversalEffect,
                ty: Class::constructor_obligation(head),
            });
        }
        for id in sig.explicit.values().copied().map(AnnotationVariable::id) {
            self.cx.mark_rigid(id);
            self.explicit_variables.insert(id);
        }
        for c in &sig.qualifiers {
            self.req(c.class, &c.ty)?;
        }
        Ok(sig)
    }

    fn scheme(&self, env: &Env, typ: &Type, allow: bool) -> R<Scheme> {
        if !allow {
            return Ok(mono(self.resolve(typ)?));
        }
        let candidate = self
            .cx
            .try_generalize(typ, &[], &[])
            .map_err(|error| self.err(error))?;
        if candidate.vars.is_empty() {
            return Ok(candidate);
        }
        let others = env.values().cloned().collect::<Vec<_>>();
        self.cx
            .try_generalize(typ, &others, &self.cx.constraints())
            .map_err(|error| self.err(error))
    }

    fn closed_integer_type(&mut self, e: &Expr) -> Option<Type> {
        // This is equivalent to defaulting each connected literal metavariable to
        // z. Only recognize closed scalar integer terms whose operators preserve z.
        // Stage metadata until the entire term has been classified.
        fn collect<'a>(e: &'a Expr, resolver: &Resolution, out: &mut Vec<&'a Expr>) -> bool {
            match e {
                Expr::Int(_) => {}
                Expr::Call(n, args)
                    if matches!(n.as_str(), "+" | "-" | "*")
                        && args.len() == 2
                        && resolver
                            .reference(e)
                            .is_some_and(|id| resolver.symbol(id).kind == SymbolKind::External) =>
                {
                    if !args.iter().all(|x| collect(x, resolver, out)) {
                        return false;
                    }
                }
                _ => return false,
            }
            out.push(e);
            true
        }
        let mut nodes = Vec::with_capacity(8);
        if !collect(e, self.resolver, &mut nodes) {
            return None;
        }
        let z = p(Prim::Z);
        for node in nodes {
            let addr = self.syntax_id(node);
            self.result.expressions.insert(addr, z.clone());
            if let Expr::Call(op, _) = node {
                self.result.operations.insert(
                    addr,
                    Operation::Numeric {
                        operator: op.clone(),
                        result: z.clone(),
                    },
                );
            }
        }
        Some(z)
    }

    pub(super) fn group(&mut self, defs: Vec<&Stmt>, env: &mut Env, effect: bool) -> R<()> {
        let default_from = self.combined_error_defaults.len();
        // Ordinary immutable values do not add a recursive header. Infer them
        // against the existing environment instead of cloning every prior value.
        if let [stmt @ Stmt::Def {
            params,
            body,
            result_type,
            start,
            ..
        }] = defs.as_slice()
        {
            if params.is_empty() {
                let id = self
                    .resolver
                    .declaration(stmt)
                    .ok_or_else(|| self.err("missing local value symbol"))?;
                if result_type.is_none() && !self.qualifiers.contains_key(start) {
                    if let Some(ty) = self.closed_integer_type(body) {
                        self.bind(env, id, mono(ty));
                        return Ok(());
                    }
                }
                let sig = self.def_signature(stmt)?;
                let pos = self.literals.len();
                self.body(env, stmt, &sig, effect)?;
                self.settle_relations()?;
                self.hint_relation_literals(pos)?;
                self.default_literals(pos)?;
                self.settle_relations()?;
                let generalize = syntactic_value(body);
                self.seal_relations(|this| {
                    let mut binders = sig
                        .explicit
                        .values()
                        .copied()
                        .map(AnnotationVariable::id)
                        .collect::<BTreeSet<_>>();
                    if generalize && this.type_has_relations(&sig.out) {
                        binders.extend(this.scheme(env, &sig.out, true)?.vars);
                    }
                    Ok(binders)
                })?;
                self.default_combined_errors(default_from, sig.args.iter(), env)?;
                self.start = *start;
                self.finish_signature(&sig, env)?;
                if matches!(body,Expr::Array(es) if es.is_empty())
                    && matches!(self.resolve(&sig.out)?,Type::Seq(x) if matches!(*x,Type::Var(_)))
                {
                    return Err(self.err("empty sequence needs an element type annotation"));
                }
                let sc = self.scheme(env, &sig.out, generalize)?;
                self.bind(env, id, sc);
                return Ok(());
            }
        }
        let mut members = Vec::with_capacity(defs.len());
        let literals = self.literals.len();
        for stmt in defs {
            let symbol = self.resolver.declaration(stmt);
            let (ty, signature, generalize) = match stmt {
                Stmt::Schema { .. } | Stmt::Sum { .. } => continue,
                Stmt::Def { params, body, .. } => {
                    if symbol.is_none() {
                        return Err(self.err("missing declaration symbol"));
                    }
                    let sig = self.def_signature(stmt)?;
                    let ty = function(sig.args.iter().cloned(), sig.out.clone());
                    (ty, Some(sig), !params.is_empty() || syntactic_value(body))
                }
                Stmt::Effect { .. } => (self.cx.fresh(), None, false),
            };
            if let Some(id) = symbol {
                // All members of this SCC see the same monomorphic headers,
                // including values that suspend a reference to a sibling.
                env.insert(id, mono(ty.clone()));
            }
            members.push(Member {
                stmt,
                symbol,
                signature,
                ty,
                generalize,
            });
        }
        for member in &mut members {
            if let Some(sig) = &member.signature {
                self.body(env, member.stmt, sig, effect)?;
            } else if let Stmt::Effect { body, start, .. } = member.stmt {
                self.start = *start;
                if !effect && self.boundaries.is_empty() {
                    return Err(self.err("expression statement in pure block"));
                }
                let t = self.expr(env, body, None, effect)?;
                if member.symbol.is_some() {
                    self.unify(&member.ty, &t)?;
                    member.ty = t;
                } else {
                    let span = self.resolver.span(body).unwrap_or(*start..*start);
                    self.discarded_results.push((t, span.start, span.end));
                }
            }
        }
        self.settle_relations()?;
        self.hint_relation_literals(literals)?;
        self.default_literals(literals)?;
        self.settle_relations()?;

        // Remove provisional headers before defaulting: a combined fallible
        // action's own unresolved exception variable must not count as an
        // external capture just because its initializer needed the SCC.
        for id in members.iter().filter_map(|member| member.symbol) {
            env.remove(&id);
        }
        if members.iter().any(|m| m.signature.is_some()) {
            self.default_combined_errors(
                default_from,
                members
                    .iter()
                    .filter_map(|m| m.signature.as_ref())
                    .flat_map(|sig| &sig.args),
                env,
            )?;
        }
        // Expansive members stay monomorphic. Their free variables also
        // protect any linked type variables in eligible siblings from
        // quantification or skolem escape.
        for member in &members {
            if let Some(id) = member.symbol.filter(|_| !member.generalize) {
                env.insert(id, mono(member.ty.clone()));
            }
        }
        self.seal_relations(|this| {
            let mut binders = BTreeSet::new();
            for member in &members {
                if let Some(sig) = &member.signature {
                    binders.extend(sig.explicit.values().copied().map(AnnotationVariable::id));
                }
                if member.generalize && this.type_has_relations(&member.ty) {
                    binders.extend(this.scheme(env, &member.ty, true)?.vars);
                }
            }
            Ok(binders)
        })?;
        for member in &members {
            if let Some(sig) = &member.signature {
                self.start = member.stmt.start();
                self.finish_signature(sig, env)?;
            }
        }
        // No body is checked against a published polymorphic scheme from
        // inside this component. All schemes share the same outer blockers.
        let mut schemes = Vec::with_capacity(members.len());
        for member in members {
            let Some(id) = member.symbol else { continue };
            self.start = member.stmt.start();
            if matches!(member.stmt, Stmt::Def { params, body: Expr::Array(es), .. }
                if params.is_empty() && es.is_empty())
                && matches!(self.resolve(&member.ty)?, Type::Seq(x) if matches!(*x, Type::Var(_)))
            {
                return Err(self.err("empty sequence needs an element type annotation"));
            }
            schemes.push((id, self.scheme(env, &member.ty, member.generalize)?));
        }
        for (id, scheme) in schemes {
            self.bind(env, id, scheme);
        }
        Ok(())
    }

    pub(super) fn local_defs(&mut self, defs: &[Stmt], env: &mut Env, effect: bool) -> R<()> {
        let positions: HashMap<_, _> = defs
            .iter()
            .enumerate()
            .filter_map(|(index, stmt)| self.resolver.declaration(stmt).map(|id| (id, index)))
            .collect();
        let mut edges = vec![BTreeSet::new(); defs.len()];
        for (index, (body, _)) in defs
            .iter()
            .enumerate()
            .filter_map(|(index, stmt)| stmt.body_and_arity().map(|body| (index, body)))
        {
            visit_references(body, self.resolver, |id| {
                if let Some(&dependency) = positions.get(&id) {
                    edges[index].insert(dependency);
                }
            });
        }

        // This order is for inference only. Resolver initialization safety
        // and HIR's eager step order remain unchanged.
        for members in strongly_connected_components(&edges) {
            self.group(members.into_iter().map(|i| &defs[i]).collect(), env, effect)?;
        }
        Ok(())
    }
}
