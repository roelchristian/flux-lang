//! Canonical annotation conversion and callable signatures.
use super::{a, b, function, o, p, result, s, AnnotationVariable, Engine, Signature, R};
use crate::parser::{TypeAnnotation, TypeAnnotationKind, TypePrimitive};
use crate::types::{ConstructorHead, Prim, Row, Type};
use std::collections::HashMap;

impl Engine<'_> {
    // Head spellings are recognized only in a declared constructor slot.
    // Elsewhere an action/optional/sequence over a hole is still a value type.
    fn annotation_head(
        &mut self,
        annotation: &TypeAnnotation,
        vars: &mut HashMap<String, AnnotationVariable>,
    ) -> R<Type> {
        use TypeAnnotationKind as K;
        let head = match &annotation.kind {
            K::Variable(name) => {
                let variable = *vars.entry(name.clone()).or_insert_with(|| {
                    AnnotationVariable::Constructor(self.cx.fresh_constructor())
                });
                let AnnotationVariable::Constructor(id) = variable else {
                    return Err(self.err(format!("{name} is not a unary constructor variable")));
                };
                ConstructorHead::Var(id)
            }
            K::Action(item) if matches!(item.kind, K::Hole) => ConstructorHead::Action,
            K::Optional(item) if matches!(item.kind, K::Hole) => ConstructorHead::Optional,
            K::Sequence(item) if matches!(item.kind, K::Hole) => ConstructorHead::Seq,
            _ => {
                return Err(
                    self.err("a unary constructor slot expects a head such as ~m, !_, ?_, or [_]")
                )
            }
        };
        Ok(Type::Constructor(Box::new(head)))
    }

    pub(super) fn annotation(
        &mut self,
        t: &TypeAnnotation,
        vars: &mut HashMap<String, AnnotationVariable>,
    ) -> R<Type> {
        let start = self.start;
        let active = self.active.take();
        // Program annotations carry authored source positions; standalone library
        // descriptors are checked by their schema construction call site.
        if !t.span.is_empty() {
            self.start = t.span.start;
            self.active = Some(t.span.clone());
        }
        let checked = self.annotation_inner(t, vars).and_then(|ty| {
            self.cx.admit_type(&ty).map_err(|error| self.err(error))?;
            Ok(ty)
        });
        self.start = start;
        self.active = active;
        checked
    }

    fn annotation_inner(
        &mut self,
        t: &TypeAnnotation,
        vars: &mut HashMap<String, AnnotationVariable>,
    ) -> R<Type> {
        use TypeAnnotationKind as K;
        Ok(match &t.kind {
            K::Primitive(p0) => p(match p0 {
                TypePrimitive::N => Prim::N,
                TypePrimitive::Z => Prim::Z,
                TypePrimitive::Q => Prim::Q,
                TypePrimitive::D => Prim::D,
                TypePrimitive::R => Prim::R,
                TypePrimitive::S => Prim::S,
                TypePrimitive::B => Prim::B,
                TypePrimitive::C => Prim::C,
                TypePrimitive::Unit => Prim::Unit,
                TypePrimitive::Cx => Prim::Cx,
            }),
            K::NamedApply(name, args) if name == crate::core::comprehensio::STREAM_TYPE => {
                let [item] = args.as_slice() else {
                    return Err(self.err("lazy comprehension expects one stream payload type"));
                };
                Type::stream(self.annotation(item, vars)?)
            }
            K::ShapedArray(t, _) => {
                self.result.has_shape_annotations = true;
                Type::dense_array(self.annotation(t, vars)?)
            }
            K::Named(name)
                if matches!(name.as_str(), "actres" | "actopt")
                    && self.schema_id(name).is_none() =>
            {
                let arity = if name == "actres" { 2 } else { 1 };
                return Err(self.err(format!("type {name} expects {arity} type argument(s)")));
            }
            K::NamedApply(name, args) if name == "actres" && self.schema_id(name).is_none() => {
                let [error, item] = args.as_slice() else {
                    return Err(self.err("type actres expects 2 type arguments"));
                };
                Type::actres(self.annotation(error, vars)?, self.annotation(item, vars)?)
            }
            K::NamedApply(name, args) if name == "actopt" && self.schema_id(name).is_none() => {
                let [item] = args.as_slice() else {
                    return Err(self.err("type actopt expects 1 type argument"));
                };
                Type::actopt(self.annotation(item, vars)?)
            }
            K::Named(name) if name == "lens" && self.schema_id(name).is_none() => {
                return Err(self.err("type lens expects 2 type arguments"));
            }
            K::NamedApply(name, args) if name == "lens" && self.schema_id(name).is_none() => {
                let [source, focus] = args.as_slice() else {
                    return Err(self.err("type lens expects 2 type arguments"));
                };
                Type::lens(
                    self.annotation(source, vars)?,
                    self.annotation(focus, vars)?,
                )
            }
            K::Named(name)
                if name == "array"
                    || (matches!(name.as_str(), "query" | "stream")
                        && self.schema_id(name).is_none()) =>
            {
                return Err(self.err(format!("type {name} expects 1 type argument")))
            }
            K::Named(name) => {
                let id = self
                    .schema_id(name)
                    .ok_or_else(|| self.err(format!("unknown type {name}")))?
                    .clone();
                if let Some(arity @ 1..) = self.nominal_arities.get(&id).copied() {
                    return Err(self.err(format!("type {name} expects {arity} type arguments")));
                }
                Type::Nominal(id)
            }
            K::NamedApply(name, args)
                if name == "array"
                    || (matches!(name.as_str(), "query" | "stream")
                        && self.schema_id(name).is_none()) =>
            {
                if args.len() != 1 {
                    return Err(self.err(format!(
                        "type {name} expects 1 type argument, found {}",
                        args.len()
                    )));
                }
                let arg = self.annotation(&args[0], vars)?;
                match name.as_str() {
                    "query" => Type::query(arg),
                    "stream" => Type::stream(arg),
                    _ => Type::dense_array(arg),
                }
            }
            K::NamedApply(name, args) => {
                let id = self
                    .schema_id(name)
                    .ok_or_else(|| self.err(format!("unknown type {name}")))?
                    .clone();
                let arity = self.nominal_arities.get(&id).copied().unwrap_or(0);
                if arity == 0 || arity != args.len() {
                    return Err(self.err(format!(
                        "type {name} expects {arity} type arguments, found {}",
                        args.len()
                    )));
                }
                let constructors = self
                    .result
                    .nominal_constructor_positions
                    .get(&id)
                    .cloned()
                    .unwrap_or_default();
                Type::Applied(
                    id,
                    args.iter()
                        .enumerate()
                        .map(|(i, a)| {
                            if constructors.contains(&i) {
                                let start = self.start;
                                let active = self.active.replace(a.span.clone());
                                self.start = a.span.start;
                                let checked = self.annotation_head(a, vars);
                                self.start = start;
                                self.active = active;
                                checked
                            } else {
                                self.annotation(a, vars)
                            }
                        })
                        .collect::<R<_>>()?,
                )
            }
            K::Variable(name) => {
                let variable = *vars.entry(name.clone()).or_insert_with(|| {
                    let Type::Var(id) = self.cx.fresh() else {
                        unreachable!("fresh ordinary variable");
                    };
                    AnnotationVariable::Type(id)
                });
                match variable {
                    AnnotationVariable::Type(id) => Type::Var(id),
                    AnnotationVariable::Row(_) => {
                        return Err(
                            self.err(format!("{name} is a row variable, not an ordinary type"))
                        )
                    }
                    AnnotationVariable::Constructor(_) => {
                        return Err(self.err(format!(
                            "{name} has unary constructor kind, not an ordinary type"
                        )))
                    }
                }
            }
            K::ConstructorApply(name, item) => {
                let variable = *vars.entry(name.clone()).or_insert_with(|| {
                    AnnotationVariable::Constructor(self.cx.fresh_constructor())
                });
                let AnnotationVariable::Constructor(id) = variable else {
                    return Err(self.err(format!("{name} was already used as an ordinary type or row variable and cannot be a unary constructor")));
                };
                Type::ApplyCtor(id, b(self.annotation(item, vars)?))
            }
            K::OpenRecord(fs, name) => {
                let variable = *vars
                    .entry(name.clone())
                    .or_insert_with(|| AnnotationVariable::Row(self.cx.fresh_row()));
                let AnnotationVariable::Row(id) = variable else {
                    let kind = match variable {
                        AnnotationVariable::Type(_) => "an ordinary type variable",
                        AnnotationVariable::Constructor(_) => "a unary constructor variable",
                        _ => unreachable!("row case excluded"),
                    };
                    return Err(self.err(format!("{name} is {kind}, not a row variable")));
                };
                let ty = Type::Record(Row {
                    fields: fs
                        .iter()
                        .map(|(n, t)| Ok((n.clone(), self.annotation(t, vars)?)))
                        .collect::<R<_>>()?,
                    tail: Some(id),
                });
                self.cx.register(&ty).map_err(|msg| self.err(msg))?;
                ty
            }
            K::Hole => self.cx.fresh(),
            K::Optional(t) => o(self.annotation(t, vars)?),
            K::Action(t) => a(self.annotation(t, vars)?),
            K::EffectAction(row, _) | K::EffectComposedAction(row, _) => {
                if !row.variables.is_empty() {
                    return Err(
                        self.err("action effect row variables require checked row elaboration")
                    );
                }
                return Err(self.err(
                    "effect requirements are supported only on an outer root declaration result",
                ));
            }
            K::ComposedAction(t) => self.composed_action_annotation(t, vars)?,
            K::Table(t) => Type::Table(b(self.annotation(t, vars)?)),
            K::PositionalTable(ts) => Type::Table(b(Type::Tuple(
                ts.iter()
                    .map(|x| self.annotation(x, vars))
                    .collect::<R<_>>()?,
            ))),
            K::Sequence(t) => s(self.annotation(t, vars)?),
            K::Tuple(ts) => Type::Tuple(
                ts.iter()
                    .map(|x| self.annotation(x, vars))
                    .collect::<R<_>>()?,
            ),
            K::Dictionary(k, v) => {
                Type::Dict(b(self.annotation(k, vars)?), b(self.annotation(v, vars)?))
            }
            K::Record(fs) => Type::Record(Row {
                fields: fs
                    .iter()
                    .map(|(name, t)| Ok((name.clone(), self.annotation(t, vars)?)))
                    .collect::<R<_>>()?,
                tail: None,
            }),
            K::Result(ok, err) => {
                self.saw_result = true;
                result(self.annotation(ok, vars)?, self.annotation(err, vars)?)
            }
            K::Function(xs, y) => {
                let args = xs
                    .iter()
                    .map(|x| self.annotation(x, vars))
                    .collect::<R<Vec<_>>>()?;
                let out = self.annotation(y, vars)?;
                self.cx
                    .admit_function(&args, &out)
                    .map_err(|error| self.err(error))?;
                function(args.into_iter(), out)
            }
        })
    }

    fn composed_action_annotation(
        &mut self,
        payload: &TypeAnnotation,
        vars: &mut HashMap<String, AnnotationVariable>,
    ) -> R<Type> {
        match self.annotation(payload, vars)? {
            Type::Optional(item) => Ok(Type::actopt(*item)),
            Type::Result(item, error) => Ok(Type::actres(*error, *item)),
            _ => Err(self.err("composed action type requires an Optional or Result payload")),
        }
    }

    pub(super) fn signature(
        &mut self,
        params: &[String],
        types: &[Option<TypeAnnotation>],
        out: Option<&TypeAnnotation>,
        root_effect_contract: bool,
    ) -> R<Signature> {
        let mut vars = HashMap::new();
        let mut args = Vec::new();
        for (i, _) in params.iter().enumerate() {
            args.push(match types.get(i).and_then(Option::as_ref) {
                Some(TypeAnnotation {
                    kind: TypeAnnotationKind::EffectAction(row, payload),
                    ..
                }) if root_effect_contract
                    && row.capabilities.is_empty()
                    && row.variables.len() == 1 =>
                {
                    a(self.annotation(payload, &mut vars)?)
                }
                Some(t) => self.annotation(t, &mut vars)?,
                None => self.cx.fresh(),
            })
        }
        let out = match out {
            Some(TypeAnnotation {
                kind: TypeAnnotationKind::EffectAction(_, payload),
                ..
            }) if root_effect_contract => a(self.annotation(payload, &mut vars)?),
            Some(TypeAnnotation {
                kind: TypeAnnotationKind::EffectComposedAction(_, payload),
                ..
            }) if root_effect_contract => self.composed_action_annotation(payload, &mut vars)?,
            Some(t) => self.annotation(t, &mut vars)?,
            None => self.cx.fresh(),
        };
        self.cx
            .admit_function(&args, &out)
            .map_err(|error| self.err(error))?;
        Ok(Signature {
            args,
            out,
            explicit: vars,
            qualifiers: vec![],
            infer_contextual: false,
        })
    }
}
