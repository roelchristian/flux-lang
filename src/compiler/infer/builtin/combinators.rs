//! Contextual inference for native action, optional, result, and sequence combinators.
use super::super::{a, b, f, o, p, result, s, Engine, Env, R};
use crate::core::operation::{ContextForm, ContextKind, ContextMethod, CoreOp, TraversalShape};
use crate::parser::Expr;
use crate::types::{Class, Prim, Type};

impl Engine<'_> {
    /// A sequence result is ambiguous: both sequences and tables map to it.
    /// The other supported result constructors each uniquely identify an
    /// input constructor, but not necessarily its payload.
    pub(in super::super) fn map_container_hint(&mut self, want: Option<&Type>) -> Option<Type> {
        match self.resolve_hint(want?)? {
            Type::Optional(_) => Some(o(self.cx.fresh())),
            Type::ApplyCtor(head, _) => Some(Type::ApplyCtor(head, b(self.cx.fresh()))),
            Type::Action(_) => Some(a(self.cx.fresh())),
            Type::Result(_, err) => Some(result(self.cx.fresh(), *err)),
            Type::Dict(key, _) => Some(Type::Dict(key, b(self.cx.fresh()))),
            t if t.actres_parts().is_some() => {
                Some(Type::actres(t.actres_parts()?.0.clone(), self.cx.fresh()))
            }
            t if t.actopt_item().is_some() => Some(Type::actopt(self.cx.fresh())),
            Type::Applied(owner, mut args)
                if self
                    .result
                    .contextual_methods
                    .contains_key(&(owner.clone(), ContextMethod::Map)) =>
            {
                let position = self.result.nominal_payload_positions[&owner];
                *args.get_mut(position)? = self.cx.fresh();
                Some(Type::Applied(owner, args))
            }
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
    ) -> R<Option<(Type, Type)>> {
        if let Type::ApplyCtor(head, _) = input {
            let (mut inputs, output) =
                self.abstract_context_signature(CoreOp::Map, *head, want, None)?;
            let source = inputs.pop().expect("map source");
            self.unify(input, &source)?;
            return Ok(Some((inputs.pop().expect("map callback"), output)));
        }
        let wanted = want.map(|ty| self.resolve(ty)).transpose()?;
        if let Some(kind) = ContextKind::outer(input).filter(|kind| kind.composed().is_some()) {
            let Some((item, error)) = kind.parts(input) else {
                return Ok(None);
            };
            let output = wanted
                .as_ref()
                .and_then(|ty| kind.parts(ty))
                .map(|(item, _)| item.clone())
                .unwrap_or_else(|| self.cx.fresh());
            return Ok(Some((
                f(item.clone(), output.clone()),
                kind.wrap(output, error),
            )));
        }
        if let Some(signature) = self.nominal_context_signature(ContextForm::Map, input, want) {
            let (mut operands, output) = signature?;
            self.unify(input, &operands.pop().expect("map source"))?;
            return Ok(Some((operands.pop().expect("map callback"), output)));
        }
        if let Some(item) = input.stream_element() {
            let mapped = wanted
                .as_ref()
                .and_then(Type::stream_element)
                .cloned()
                .unwrap_or_else(|| self.cx.fresh());
            return Ok(Some((
                f(item.clone(), mapped.clone()),
                Type::stream(mapped),
            )));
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
                let Some(item) = t.array_element() else {
                    return Ok(None);
                };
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
        Ok(Some((f(source.clone(), mapped.clone()), output)))
    }

    /// Share the rank-one contract between direct calls and instantiation of
    /// first-class references. Expected types only specialize the applicable
    /// context. A nested result remains ordinary action payload data unless
    /// the qualified fallible-action operation explicitly sequences it.
    pub(super) fn context_signature(
        &mut self,
        op: CoreOp,
        want: Option<&Type>,
        source: Option<&Type>,
    ) -> R<(Vec<Type>, Type)> {
        if op.optional_utility() {
            return Ok(self.optional_signature(op, want));
        }
        use ContextForm::*;
        let signature = op
            .context_signature()
            .expect("operation with a contextual signature");
        let kind = signature.kind;
        let form = signature.form;
        let wanted = want.map(|ty| self.resolve(ty)).transpose()?;
        let output_kind = if form == Unwrap {
            kind.composed().expect("composed action unwrap").0
        } else {
            kind
        };
        let (payload, error) = wanted
            .as_ref()
            .and_then(|ty| output_kind.parts(ty))
            .map_or((None, None), |(item, error)| (Some(item), error));
        if form.collects() {
            if let Some(dense) = source.or(payload).filter(|ty| ty.array_element().is_some()) {
                if signature.traversal_shape(dense).is_none() {
                    return Err(self.err("this ordered effect does not support dense traversal"));
                }
            }
        }
        let shape = source
            .and_then(|ty| signature.traversal_shape(ty))
            .or_else(|| payload.and_then(|ty| signature.traversal_shape(ty)))
            .unwrap_or(TraversalShape::Sequence);
        self.require_structure(shape)?;
        let (payload, shape_error) = if form.collects() {
            let shaped = payload.and_then(|ty| shape.parts(ty));
            (
                shaped.map(|(item, _)| item),
                shaped.and_then(|(_, error)| error).or_else(|| {
                    source
                        .and_then(|ty| shape.parts(ty))
                        .and_then(|(_, error)| error)
                }),
            )
        } else {
            (payload, None)
        };
        let element = payload.cloned().unwrap_or_else(|| self.cx.fresh());
        let item = self.cx.fresh();
        let shape_error = shape.has_error().then(|| {
            self.saw_result = true;
            shape_error.cloned().unwrap_or_else(|| self.cx.fresh())
        });
        let structure = |ty| shape.wrap(ty, shape_error.as_ref());
        let error = if kind.has_error() {
            self.saw_result = true;
            Some(error.cloned().unwrap_or_else(|| self.cx.fresh()))
        } else {
            None
        };
        let wrap = |ty| kind.wrap(ty, error.as_ref());
        if form == Bimap {
            let incoming = self.cx.fresh();
            return Ok((
                vec![
                    f(item.clone(), element.clone()),
                    f(
                        incoming.clone(),
                        error.as_ref().expect("result error").clone(),
                    ),
                    kind.wrap(item, Some(&incoming)),
                ],
                wrap(element),
            ));
        }
        Ok(match form {
            Wrap => {
                let (raw, _) = kind.composed().expect("composed action wrap");
                (
                    vec![raw.wrap(element.clone(), error.as_ref())],
                    wrap(element),
                )
            }
            Unwrap => (
                vec![wrap(element.clone())],
                output_kind.wrap(element, error.as_ref()),
            ),
            Lift => (vec![a(element.clone())], wrap(element)),
            FromInner => {
                let (_, inner) = kind.composed().expect("composed action lifting");
                (
                    vec![inner.wrap(element.clone(), error.as_ref())],
                    wrap(element),
                )
            }
            Recover => {
                let incoming = error.as_ref().map(|_| self.cx.fresh());
                let handler_input = incoming.as_ref().cloned().unwrap_or_else(|| p(Prim::Unit));
                (
                    vec![
                        f(handler_input, wrap(element.clone())),
                        kind.wrap(element.clone(), incoming.as_ref()),
                    ],
                    wrap(element),
                )
            }
            _ => self.context_types(form, item, element, wrap, structure),
        })
    }

    fn require_structure(&mut self, shape: TraversalShape) -> R<()> {
        if let TraversalShape::Abstract(head) = shape {
            self.req(Class::Traversable, &Class::constructor_obligation(head))?;
        }
        Ok(())
    }

    fn abstract_context_signature(
        &mut self,
        op: CoreOp,
        head: u32,
        want: Option<&Type>,
        source: Option<&Type>,
    ) -> R<(Vec<Type>, Type)> {
        let form = ContextForm::evidence_form(op).expect("contextual surface operator");
        let capability = form
            .capability()
            .expect("supported contextual evidence form");
        self.req(
            Class::from_contextual(capability),
            &Class::constructor_obligation(head),
        )?;
        let payload = match want.map(|ty| self.resolve(ty)).transpose()? {
            Some(Type::ApplyCtor(id, item)) if id == head => Some(*item),
            _ => None,
        };
        let (element, shape, shape_error) = if form.collects() {
            let shape = source
                .and_then(TraversalShape::of)
                .or_else(|| payload.as_ref().and_then(TraversalShape::of))
                .unwrap_or(TraversalShape::Sequence);
            if shape == TraversalShape::Dense {
                return Err(
                    self.err("dense traversal requires a concrete non-Cartesian ordered effect")
                );
            }
            let shaped = payload.as_ref().and_then(|ty| shape.parts(ty));
            let element = shaped.map(|(item, _)| item.clone());
            let error = shape.has_error().then(|| {
                self.saw_result = true;
                shaped
                    .and_then(|(_, error)| error)
                    .or_else(|| {
                        source
                            .and_then(|ty| shape.parts(ty))
                            .and_then(|(_, error)| error)
                    })
                    .cloned()
                    .unwrap_or_else(|| self.cx.fresh())
            });
            (element, shape, error)
        } else {
            (payload, TraversalShape::Sequence, None)
        };
        self.require_structure(shape)?;
        let element = element.unwrap_or_else(|| self.cx.fresh());
        let item = self.cx.fresh();
        Ok(self.context_types(
            form,
            item,
            element,
            |ty| Type::ApplyCtor(head, b(ty)),
            |ty| shape.wrap(ty, shape_error.as_ref()),
        ))
    }

    fn nominal_context_signature(
        &mut self,
        form: ContextForm,
        selector: &Type,
        want: Option<&Type>,
    ) -> Option<R<(Vec<Type>, Type)>> {
        let role = ContextMethod::from_form(form)?;
        let (owner, fixed_template) = selector.nominal_parts()?;
        let position = *self.result.nominal_payload_positions.get(owner)?;
        fixed_template.get(position)?;
        if !self
            .result
            .contextual_methods
            .contains_key(&(owner.clone(), role))
        {
            return None;
        }
        if let Err(error) = self.require_nominal_role(role, selector) {
            return Some(Err(error));
        }
        let payload = |ty: Type| match ty {
            Type::Applied(other, args) if &other == owner => args.into_iter().nth(position),
            _ => None,
        };
        let element = want
            .and_then(|ty| self.resolve_hint(ty))
            .and_then(payload)
            .unwrap_or_else(|| self.cx.fresh());
        let item = self.cx.fresh();
        Some(Ok(self.context_types(
            form,
            item,
            element,
            |ty| {
                let mut args = fixed_template.to_vec();
                args[position] = ty;
                Type::Applied(owner.clone(), args)
            },
            |ty| ty,
        )))
    }

    fn context_types(
        &mut self,
        form: ContextForm,
        item: Type,
        element: Type,
        wrap: impl Fn(Type) -> Type,
        structure: impl Fn(Type) -> Type,
    ) -> (Vec<Type>, Type) {
        use ContextForm::*;
        match form {
            Pure => (vec![element.clone()], wrap(element)),
            Map => (
                vec![f(item.clone(), element.clone()), wrap(item)],
                wrap(element),
            ),
            Apply => (
                vec![wrap(f(item.clone(), element.clone())), wrap(item)],
                wrap(element),
            ),
            Join => (vec![wrap(wrap(element.clone()))], wrap(element)),
            Lift2 => {
                let right = self.cx.fresh();
                (
                    vec![
                        f(item.clone(), f(right.clone(), element.clone())),
                        wrap(item),
                        wrap(right),
                    ],
                    wrap(element),
                )
            }
            Bind => (
                vec![f(item.clone(), wrap(element.clone())), wrap(item)],
                wrap(element),
            ),
            Traverse => (
                vec![f(item.clone(), wrap(element.clone())), structure(item)],
                wrap(structure(element)),
            ),
            Collect => (
                vec![structure(wrap(element.clone()))],
                wrap(structure(element)),
            ),
            Bimap | Wrap | Unwrap | Lift | FromInner | Recover => {
                unreachable!("explicit contextual transformation")
            }
        }
    }

    fn optional_signature(&mut self, op: CoreOp, want: Option<&Type>) -> (Vec<Type>, Type) {
        use CoreOp::*;
        let want = want.and_then(|ty| self.resolve_hint(ty));
        let unit = p(Prim::Unit);
        if op == OptFold {
            let input = self.cx.fresh();
            let output = want.unwrap_or_else(|| self.cx.fresh());
            return (
                vec![
                    f(unit, output.clone()),
                    f(input.clone(), output.clone()),
                    o(input),
                ],
                output,
            );
        }
        if op == OptGuard {
            return (vec![p(Prim::B)], o(unit));
        }
        let item = match want {
            Some(Type::Optional(inner)) => *inner,
            _ => self.cx.fresh(),
        };
        let output = o(item.clone());
        let inputs = match op {
            OptOrElse => vec![f(unit, output.clone()), output.clone()],
            OptFilter => vec![f(item, p(Prim::B)), output.clone()],
            OptJoin => vec![o(output.clone())],
            OptZip => {
                let (left, right) = match item {
                    Type::Tuple(mut items) if items.len() == 2 => {
                        let right = items.pop().unwrap();
                        (items.pop().unwrap(), right)
                    }
                    _ => (self.cx.fresh(), self.cx.fresh()),
                };
                let output = o(Type::Tuple(vec![left.clone(), right.clone()]));
                return (vec![o(left), o(right)], output);
            }
            _ => unreachable!("registered optional utility"),
        };
        (inputs, output)
    }

    pub(super) fn context_call(
        &mut self,
        env: &Env,
        op: CoreOp,
        args: &[Expr],
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        if op
            .context_signature()
            .is_some_and(|sig| sig.form.collects())
        {
            return self.context_traversal_call(env, op, args, want, effect);
        }
        let (input, output) = self.context_signature(op, want, None)?;
        self.check_context_operands(env, op, args, (input, output), effect)
    }

    fn check_context_operands(
        &mut self,
        env: &Env,
        op: CoreOp,
        args: &[Expr],
        (input, output): (Vec<Type>, Type),
        effect: bool,
    ) -> R<Type> {
        use CoreOp::{ActionLift2, OptLift2, ResLift2, SeqLift2};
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
            3 if first_typed && matches!(op, ActionLift2 | OptLift2 | ResLift2 | SeqLift2) => {
                &[0, 1, 2]
            }
            3 if matches!(op, ActionLift2 | OptLift2 | ResLift2 | SeqLift2) => &[1, 2, 0],
            3 => &[2, 0, 1],
            _ => unreachable!("registered contextual arity"),
        };
        let mut bottom = false;
        for &i in order {
            bottom |= self.expr(env, &args[i], Some(&input[i]), effect)? == Type::Never;
        }
        Ok(if bottom { Type::Never } else { output })
    }

    fn context_traversal_call(
        &mut self,
        env: &Env,
        op: CoreOp,
        args: &[Expr],
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        let alias = op.context_alias();
        let source_index = args.len() - 1;
        let wanted = want.map(|ty| self.resolve(ty)).transpose()?;
        let selected = if alias {
            wanted.as_ref().and_then(|ty| op.context_identity(ty, None))
        } else {
            Some(op)
        };
        let abstract_head = match wanted.as_ref() {
            Some(Type::ApplyCtor(id, _)) if alias => Some(*id),
            _ => None,
        };
        let raw_source = &args[source_index];
        let hinted = selected
            .and_then(CoreOp::context_signature)
            .and_then(|sig| {
                let (source_shape, _) = sig.kind.parts(wanted.as_ref()?)?;
                sig.traversal_shape(source_shape)
                    .map(|_| source_shape.clone())
            })
            .or_else(|| match wanted.as_ref() {
                Some(Type::ApplyCtor(_, shape))
                    if abstract_head.is_some() && TraversalShape::of(shape).is_some() =>
                {
                    Some((**shape).clone())
                }
                _ => None,
            });
        let hinted = hinted.or_else(|| {
            let (_, payload) = self.ordered_effect_payload(wanted.as_ref()?)?;
            TraversalShape::of(payload).map(|_| payload.clone())
        });
        let outline = hinted.or_else(|| {
            let mut constructor = raw_source;
            while let Expr::Block(_, Some(tail)) = constructor {
                constructor = tail;
            }
            let shape = match constructor {
                Expr::Array(_) => TraversalShape::Sequence,
                Expr::Call(name, _) if name == "#*" => TraversalShape::Dense,
                // Before shape overloading, traversal supplied Sequence as
                // the expected type for this otherwise ambiguous injection.
                Expr::Call(name, _) if name == "@1" => TraversalShape::Sequence,
                Expr::Call(name, _) if name == "?1" => TraversalShape::Optional,
                Expr::Name(name) if name == "?0" => TraversalShape::Optional,
                Expr::Call(name, _) if matches!(name.as_str(), "^0" | "^1") => {
                    TraversalShape::Result
                }
                _ => return None,
            };
            let error = shape.has_error().then(|| self.cx.fresh());
            Some(shape.wrap(self.cx.fresh(), error.as_ref()))
        });
        let (source_hint, callback_hint) = if let Some(target) = selected {
            let (mut operands, _) = self.context_signature(target, want, outline.as_ref())?;
            let source = operands.pop();
            (source.filter(|_| outline.is_some()), operands.pop())
        } else if let Some(head) = abstract_head {
            let (mut operands, _) =
                self.abstract_context_signature(op, head, want, outline.as_ref())?;
            let source = operands.pop();
            (source.filter(|_| outline.is_some()), operands.pop())
        } else {
            let element = self.cx.fresh();
            let source_hint = outline.as_ref().and_then(|ty| {
                let shape = TraversalShape::of(ty)?;
                let (_, error) = shape.parts(ty)?;
                Some(shape.wrap(element.clone(), error))
            });
            let callback_hint = (source_index == 1).then(|| {
                let result = wanted
                    .as_ref()
                    .and_then(|ty| self.ordered_effect_payload(ty))
                    .and_then(|(owner, shaped)| {
                        let (payload, _) = TraversalShape::of(shaped)?.parts(shaped)?;
                        Some(Type::Applied(owner.clone(), vec![payload.clone()]))
                    })
                    .unwrap_or_else(|| self.cx.fresh());
                f(element, result)
            });
            (source_hint, callback_hint)
        };
        // Known callbacks can fix numeric literals in a sequence, optional
        // or successful result before its source is checked. A callback
        // whose overload needs the source is typed after it.
        let callback_first = callback_hint.is_some()
            && (self.known_callee(env, &args[0])
                || matches!(&args[0], Expr::TypedLambda(_, ts, _) if ts.iter().all(Option::is_some)));
        let callback = if callback_first {
            Some(self.expr(env, &args[0], callback_hint.as_ref(), effect)?)
        } else {
            None
        };
        let source = self.expr(env, raw_source, source_hint.as_ref(), effect)?;
        let source = self.resolve(&source)?;
        let callback = if let (None, Some(hint @ Type::Fun(input, _))) = (&callback, &callback_hint)
        {
            if let Some(actual) = self
                .nominal_structure_item(ContextMethod::Traverse, &source)
                .or_else(|| {
                    TraversalShape::of(&source)
                        .and_then(|shape| shape.parts(&source))
                        .map(|(item, _)| item)
                })
            {
                self.unify(input, actual)?;
            }
            Some(self.expr(env, &args[0], Some(hint), effect)?)
        } else {
            callback
        };
        if source == Type::Never || callback == Some(Type::Never) {
            return Ok(Type::Never);
        }
        let inputs = match callback {
            Some(callback) => vec![callback, source],
            None => vec![source],
        };
        if alias {
            self.context_alias_types(op, &inputs, want)
        } else {
            self.concrete_context_types(op, &inputs, want)
        }
    }

    pub(super) fn concrete_context_types(
        &mut self,
        op: CoreOp,
        xs: &[Type],
        want: Option<&Type>,
    ) -> R<Type> {
        let source = op
            .context_signature()
            .filter(|sig| sig.form.collects())
            .and_then(|_| xs.last())
            .map(|ty| self.resolve(ty))
            .transpose()?;
        let (input, output) = self.context_signature(op, want, source.as_ref())?;
        for (actual, expected) in xs.iter().zip(&input) {
            self.unify(actual, expected)?;
        }
        Ok(output)
    }

    fn unknown_context(&self, op: CoreOp) -> super::super::InferError {
        let name = crate::builtins::for_operation(op)
            .expect("registered contextual alias")
            .canonical;
        self.err(format!("{name} needs a concrete supported context; annotate the result or contextual source, or select a qualified operation"))
    }

    fn expected_contextual_pure(&self, want: Option<&Type>) -> R<CoreOp> {
        let wanted = want.map(|ty| self.resolve(ty)).transpose()?;
        match wanted {
            None | Some(Type::Var(_)) => {
                Err(self.err("ambiguous @1 result context; annotate an optional, result, action or sequence type"))
            }
            Some(ty) => CoreOp::contextual_pure(&ty).ok_or_else(|| self.err(format!(
                "@1 needs an optional, result, action or sequence result type, found {ty}"
            ))),
        }
    }

    pub(super) fn context_alias_types(
        &mut self,
        op: CoreOp,
        xs: &[Type],
        want: Option<&Type>,
    ) -> R<Type> {
        let wanted = want.map(|ty| self.resolve(ty)).transpose()?;
        if let Some(form) = ContextForm::alias(op).filter(|form| form.collects()) {
            if let Some(output) = self.nominal_traversal_type(form, xs, wanted.as_ref())? {
                return Ok(output);
            }
            if let Some(output) = self.ordered_traversal_type(form, xs, wanted.as_ref())? {
                return Ok(output);
            }
        }
        let first = self.resolve(&xs[0])?;
        let second = xs.get(1).map(|ty| self.resolve(ty)).transpose()?;
        let selector = op.context_selector(&first, second.as_ref());
        let abstract_head = match wanted.as_ref() {
            Some(Type::ApplyCtor(head, _)) => Some(*head),
            _ if op != CoreOp::ContextPure => match selector {
                Some(Type::ApplyCtor(head, _)) => Some(*head),
                _ => None,
            },
            _ => None,
        };
        let (input, output) = if let Some(head) = abstract_head {
            let source = if matches!(op, CoreOp::ContextTraverse | CoreOp::ContextCollect) {
                Some(second.as_ref().unwrap_or(&first))
            } else {
                None
            };
            self.abstract_context_signature(op, head, want, source)?
        } else if let Some(signature) = (if op == CoreOp::ContextPure {
            wanted.as_ref()
        } else {
            match selector {
                Some(Type::Var(_)) => wanted.as_ref(),
                _ => selector,
            }
        })
        .and_then(|ty| {
            self.nominal_context_signature(ContextForm::alias(op).expect("context alias"), ty, want)
        }) {
            signature?
        } else {
            let target = if op == CoreOp::ContextPure {
                self.expected_contextual_pure(want)?
            } else {
                selector
                    .and_then(|src| op.context_identity(src, wanted.as_ref()))
                    .ok_or_else(|| self.unknown_context(op))?
            };
            return self.concrete_context_types(target, xs, want);
        };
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
        if matches!(op, CoreOp::ContextTraverse | CoreOp::ContextCollect) {
            return self.context_traversal_call(env, op, args, want, effect);
        }
        if let Some(Type::ApplyCtor(head, _)) = want.map(|ty| self.resolve(ty)).transpose()? {
            let signature = self.abstract_context_signature(op, head, want, None)?;
            return self.check_context_operands(env, op, args, signature, effect);
        }
        let form = ContextForm::alias(op).expect("context alias");
        if let Some(signature) = want
            .map(|ty| self.resolve(ty))
            .transpose()?
            .and_then(|ty| self.nominal_context_signature(form, &ty, want))
        {
            return self.check_context_operands(env, op, args, signature?, effect);
        }
        if op == CoreOp::ContextPure {
            let target = self.expected_contextual_pure(want)?;
            return self.context_call(env, target, args, want, effect);
        }
        if let Some(target) = want
            .map(|ty| self.resolve(ty))
            .transpose()?
            .and_then(|ty| op.context_identity(&ty, None))
        {
            return self.context_call(env, target, args, want, effect);
        }
        let source = self.expr(env, &args[1], None, effect)?;
        if source == Type::Never {
            self.expr(env, &args[0], None, effect)?;
            return Ok(Type::Never);
        }
        let source = self.resolve(&source)?;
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
        let (input, output) = if let Type::ApplyCtor(head, _) = source {
            self.abstract_context_signature(op, head, want, None)?
        } else if let Some(signature) = self.nominal_context_signature(form, &source, want) {
            signature?
        } else {
            let target = op
                .context_identity(&source, None)
                .ok_or_else(|| self.unknown_context(op))?;
            self.context_signature(target, want, None)?
        };
        self.unify(&source, &input[1])?;
        if self.expr(env, &args[0], Some(&input[0]), effect)? == Type::Never {
            Ok(Type::Never)
        } else {
            Ok(output)
        }
    }

    pub(super) fn result_constructor(&mut self, op: &str, want: Option<&Type>) -> (Type, Type) {
        let (ok, err) = match want.and_then(|ty| self.resolve_hint(ty)) {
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
        let wanted = want.map(|w| self.resolve(w)).transpose()?;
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
