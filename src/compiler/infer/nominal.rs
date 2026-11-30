//! Lexical schemas, nominal sums, constructors, and standard errors.
use super::{function, mono, AnnotationVariable, Constructor, Engine, R};
use crate::parser::{Expr, Stmt, TypeAnnotation};
use crate::resolve::SymbolId;
use crate::types::{ConstructorHead, InferCtx, NominalId, Row, Type};
use std::collections::{HashMap, HashSet};

impl Engine<'_> {
    fn nominal_parameter(cx: &mut InferCtx, constructor: bool) -> AnnotationVariable {
        if constructor {
            AnnotationVariable::Constructor(cx.fresh_constructor())
        } else {
            let Type::Var(id) = cx.fresh() else {
                unreachable!("fresh ordinary type")
            };
            AnnotationVariable::Type(id)
        }
    }

    fn parameter_type(v: AnnotationVariable) -> Type {
        match v {
            AnnotationVariable::Constructor(id) => {
                Type::Constructor(Box::new(ConstructorHead::Var(id)))
            }
            AnnotationVariable::Type(id) => Type::Var(id),
            AnnotationVariable::Row(_) => unreachable!("row is not a nominal parameter"),
        }
    }

    pub(super) fn standard_type(name: &str) -> Type {
        Type::Nominal(NominalId {
            id: crate::standard_errors::owner_id(name).expect("known standard error type"),
            name: name.to_owned(),
        })
    }

    pub(super) fn install_standard_errors(&mut self, imports: &[String]) -> R<()> {
        for &name in crate::standard_errors::OWNERS {
            if name != "ioerr"
                && !imports
                    .iter()
                    .any(|module| crate::parser::standard_owners(module).contains(&name))
            {
                continue;
            }
            let Type::Nominal(id) = Self::standard_type(name) else {
                unreachable!()
            };
            self.schema_scopes[0].insert(name.into(), id);
        }
        for &name in crate::standard_errors::OWNERS {
            let Type::Nominal(owner) = Self::standard_type(name) else {
                unreachable!()
            };
            let mut ids = Vec::new();
            for v in crate::standard_errors::variants(name) {
                if let Some(id) = self.resolver.standard_constructor(name, v.name) {
                    let mut payload = Vec::new();
                    for t in v.payload {
                        payload.push(if crate::standard_errors::owner_id(t).is_some() {
                            Self::standard_type(t)
                        } else {
                            let meta = crate::parser::parse_type_annotation(t)
                                .map_err(|e| self.err(e.message))?;
                            self.annotation(&meta, &mut HashMap::new())?
                        });
                    }
                    self.result.bindings.insert(
                        id,
                        mono(function(
                            payload.iter().cloned(),
                            Type::Nominal(owner.clone()),
                        )),
                    );
                    self.result.constructors.insert(
                        id,
                        Constructor {
                            owner: owner.clone(),
                            id,
                            payload,
                        },
                    );
                    ids.push(id);
                }
            }
            if !ids.is_empty() {
                self.sums.insert(owner, ids);
            }
        }
        self.install_capabilities(self.sums.keys().cloned().collect::<Vec<_>>());
        Ok(())
    }

    pub(super) fn schema_id(&self, name: &str) -> Option<&NominalId> {
        self.schema_scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
    }

    pub(super) fn schema_headers(&mut self, defs: &[Stmt]) -> R<()> {
        for stmt in defs {
            if let Stmt::Schema { name, start, .. } | Stmt::Sum { name, start, .. } = stmt {
                self.start = *start;
                if matches!(name.as_str(), "n" | "z" | "q" | "d" | "r" | "b" | "s" | "c") {
                    return Err(self.err(format!("{name} is reserved in the type namespace")));
                }
                let symbol = self
                    .resolver
                    .declaration(stmt)
                    .ok_or_else(|| self.err("missing nominal declaration identity"))?;
                let id = NominalId {
                    id: symbol.0,
                    name: name.clone(),
                };
                self.schema_scopes
                    .last_mut()
                    .expect("lexical schema scope")
                    .insert(name.clone(), id.clone());
                let (type_params, constructor_params) = match stmt {
                    Stmt::Schema {
                        type_params,
                        constructor_params,
                        ..
                    }
                    | Stmt::Sum {
                        type_params,
                        constructor_params,
                        ..
                    } => (type_params, constructor_params),
                    _ => unreachable!(),
                };
                if !constructor_params.is_empty() {
                    self.result
                        .nominal_constructor_positions
                        .insert(id.clone(), constructor_params.clone());
                }
                self.nominal_arities.insert(id.clone(), type_params.len());
                if type_params.iter().collect::<HashSet<_>>().len() != type_params.len() {
                    return Err(self.err("duplicate nominal type parameter"));
                }
                let args = (0..type_params.len())
                    .map(|i| {
                        Self::parameter_type(Self::nominal_parameter(
                            &mut self.cx,
                            constructor_params.contains(&i),
                        ))
                    })
                    .collect::<Vec<_>>();
                if matches!(stmt, Stmt::Schema { .. }) {
                    self.result.schema_params.insert(
                        id.clone(),
                        args.iter()
                            .map(|t| t.variable_id().expect("nominal parameter variable"))
                            .collect(),
                    );
                }
                let ty = if args.is_empty() {
                    mono(Type::Nominal(id))
                } else {
                    self.cx
                        .try_generalize(&Type::Applied(id, args), &[], &[])
                        .map_err(|error| self.err(error))?
                };
                self.result.bindings.insert(symbol, ty);
            }
        }
        for stmt in defs {
            match stmt {
                Stmt::Schema {
                    name,
                    fields,
                    type_params,
                    constructor_params,
                    start,
                } => {
                    self.start = *start;
                    let id = self
                        .schema_id(name)
                        .expect("schema header installed")
                        .clone();
                    self.install_schema(id, type_params, constructor_params, fields)?;
                }
                Stmt::Sum {
                    name,
                    type_params,
                    constructor_params,
                    variants,
                    start,
                } => {
                    self.start = *start;
                    let owner = self.schema_id(name).expect("sum header installed").clone();
                    let mut ids = Vec::new();
                    for variant in variants {
                        self.start = variant.start;
                        let id = self.resolver.variant(variant).ok_or_else(|| {
                            self.err(format!("missing constructor identity for {}", variant.name))
                        })?;
                        let mut vars = type_params
                            .iter()
                            .enumerate()
                            .map(|(i, name)| {
                                (
                                    name.clone(),
                                    Self::nominal_parameter(
                                        &mut self.cx,
                                        constructor_params.contains(&i),
                                    ),
                                )
                            })
                            .collect::<HashMap<_, _>>();
                        let args = type_params
                            .iter()
                            .map(|name| Self::parameter_type(vars[name]))
                            .collect::<Vec<_>>();
                        let declared = args
                            .iter()
                            .flat_map(|t| self.free_vars(t))
                            .collect::<HashSet<_>>();
                        let mut payload = Vec::new();
                        for spelling in &variant.payload {
                            let t = self.annotation(spelling, &mut vars)?;
                            if self.free_vars(&t).iter().any(|id| !declared.contains(id)) {
                                return Err(self.err(
                                    "undeclared type variable or hole in sum constructor payload",
                                ));
                            }
                            payload.push(t);
                        }
                        let result = if args.is_empty() {
                            Type::Nominal(owner.clone())
                        } else {
                            Type::Applied(owner.clone(), args)
                        };
                        self.cx
                            .admit_function(&payload, &result)
                            .map_err(|error| self.err(error))?;
                        let ty = function(payload.iter().cloned(), result);
                        self.result.bindings.insert(
                            id,
                            self.cx
                                .try_generalize(&ty, &[], &[])
                                .map_err(|error| self.err(error))?,
                        );
                        self.result.constructors.insert(
                            id,
                            Constructor {
                                owner: owner.clone(),
                                id,
                                payload,
                            },
                        );
                        ids.push(id);
                    }
                    self.sums.insert(owner, ids);
                }
                _ => {}
            }
        }
        let owners = defs
            .iter()
            .filter_map(|stmt| match stmt {
                Stmt::Schema { name, .. } | Stmt::Sum { name, .. } => self.schema_id(name).cloned(),
                _ => None,
            })
            .collect::<Vec<_>>();
        self.install_capabilities(owners);
        Ok(())
    }

    pub(super) fn constructor_type(&mut self, e: &Expr) -> Option<Type> {
        let id = self.resolver.reference(e)?;
        self.result.constructors.get(&id)?;
        let scheme = self.result.bindings.get(&id)?;
        Some(self.cx.try_instantiate(scheme).ok()?.0)
    }

    pub(super) fn match_constructor_signature(&mut self, id: SymbolId) -> R<(Type, Vec<Type>)> {
        let arity = self
            .result
            .constructors
            .get(&id)
            .ok_or_else(|| self.err("unknown constructor"))?
            .payload
            .len();
        let scheme = self
            .result
            .bindings
            .get(&id)
            .ok_or_else(|| self.err("missing constructor scheme"))?;
        let (mut result, _) = self
            .cx
            .try_instantiate(scheme)
            .map_err(|error| self.err(error))?;
        let mut payload = Vec::with_capacity(arity);
        for _ in 0..arity {
            let Type::Fun(arg, rest) = result else {
                return Err(self.err("invalid checked constructor scheme"));
            };
            payload.push(*arg);
            result = *rest;
        }
        Ok((result, payload))
    }

    pub(super) fn match_constructor(&mut self, id: SymbolId, subject: &Type) -> R<Vec<Type>> {
        let (result, payload) = self.match_constructor_signature(id)?;
        self.unify(&result, subject)?;
        payload
            .iter()
            .map(|p| self.resolve(p))
            .collect::<R<Vec<_>>>()
    }

    pub(super) fn match_constructors(&mut self, t: &Type) -> R<Vec<(SymbolId, Vec<Type>)>> {
        let ty = self.resolve(t)?;
        let owner = match &ty {
            Type::Nominal(owner) | Type::Applied(owner, _) => owner,
            _ => return Ok(vec![]),
        };
        let ids = self.sums.get(owner).cloned().unwrap_or_default();
        ids.into_iter()
            .map(|id| Ok((id, self.match_constructor(id, &ty)?)))
            .collect()
    }

    fn install_schema(
        &mut self,
        id: NominalId,
        params: &[String],
        constructors: &std::collections::BTreeSet<usize>,
        fields: &[(String, TypeAnnotation)],
    ) -> R<()> {
        let formals = &self.result.schema_params[&id];
        let mut vars = params
            .iter()
            .cloned()
            .zip(formals.iter().copied().enumerate().map(|(i, id)| {
                if constructors.contains(&i) {
                    AnnotationVariable::Constructor(id)
                } else {
                    AnnotationVariable::Type(id)
                }
            }))
            .collect();
        let declared: HashSet<_> = formals.iter().copied().collect();
        let mut row = Row {
            fields: vec![],
            tail: None,
        };
        let mut seen = HashSet::new();
        for (name, annotation) in fields {
            let ty = self.annotation(annotation, &mut vars)?;
            if self.free_vars(&ty).iter().any(|v| !declared.contains(v)) {
                let mut error = self.err(format!("nominal field {name} requires a closed type using only declared type parameters"));
                error.start = annotation.span.start;
                error.end = annotation.span.end;
                return Err(error);
            }
            if !seen.insert(name) {
                return Err(self.err(format!("duplicate field {name}")));
            }
            row.fields.push((name.clone(), ty));
        }
        self.cx
            .admit_instantiation(row.fields.iter().map(|(_, ty)| ty), &[], &[])
            .map_err(|error| self.err(error))?;
        self.schemas.insert(id, row);
        Ok(())
    }

    pub(super) fn is_record_schema(&self, ty: &Type) -> bool {
        ty.nominal_parts().is_some_and(|(owner, args)| {
            self.result
                .schema_params
                .get(owner)
                .is_some_and(|params| params.len() == args.len())
        })
    }

    pub(super) fn instantiated_schema(&self, ty: &Type) -> Option<Row> {
        let (owner, args) = ty.nominal_parts()?;
        let template = self.schemas.get(owner)?;
        let params = self.result.schema_params.get(owner)?;
        self.cx
            .admit_instantiation(template.fields.iter().map(|(_, ty)| ty), params, args)
            .ok()?;
        template.instantiate(params, args)
    }

    /// Fresh positional arguments per construction; use the caller's checked
    /// expectation before field inference (including for nested record literals).
    pub(super) fn record_instance(&mut self, id: NominalId, want: Option<&Type>) -> R<(Type, Row)> {
        let params = self
            .result
            .schema_params
            .get(&id)
            .ok_or_else(|| self.err(format!("unknown schema {}", id.name)))?;
        let template = self
            .schemas
            .get(&id)
            .ok_or_else(|| self.err(format!("unknown schema {}", id.name)))?;
        if params.is_empty() {
            self.cx
                .admit_instantiation(template.fields.iter().map(|(_, ty)| ty), &[], &[])
                .map_err(|error| self.err(error))?;
            return Ok((Type::Nominal(id), template.clone()));
        }
        let constructors = self
            .result
            .nominal_constructor_positions
            .get(&id)
            .cloned()
            .unwrap_or_default();
        let args: Vec<_> = (0..params.len())
            .map(|i| {
                Self::parameter_type(Self::nominal_parameter(
                    &mut self.cx,
                    constructors.contains(&i),
                ))
            })
            .collect();
        {
            let used: HashSet<_> = template
                .fields
                .iter()
                .flat_map(|(_, ty)| self.free_vars(ty))
                .collect();
            for (&param, arg) in params.iter().zip(&args) {
                if !used.contains(&param) {
                    self.phantom_args.push((
                        arg.clone(),
                        self.start,
                        self.active.as_ref().map_or(self.start, |r| r.end),
                    ));
                }
            }
        }
        self.cx
            .admit_instantiation(template.fields.iter().map(|(_, ty)| ty), params, &args)
            .map_err(|error| self.err(error))?;
        let row = template
            .instantiate(params, &args)
            .ok_or_else(|| self.err("invalid schema type expansion"))?;
        let ty = Type::Applied(id, args);
        if let Some(expected) = want {
            // An unrelated expected type must not mask an error in an earlier
            // authored field. It will be checked by ordinary expression inference.
            let expected = self.resolve(expected)?;
            if ty.nominal_parts().map(|(n, _)| n) == expected.nominal_parts().map(|(n, _)| n) {
                self.unify(&ty, &expected)?;
            }
        }
        Ok((ty, row))
    }
}
