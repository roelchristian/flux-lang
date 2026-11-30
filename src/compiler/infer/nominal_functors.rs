//! A nominal context registers each source callable's own rank-one signature.
use super::{function, AnnotationVariable, Engine, R};
use crate::{
    core::operation::{ContextMethod, OrderedEffectCarrier},
    parser::{Program, Stmt},
    types::{
        nominal_context_requirements, valid_nominal_context_scheme, Class, Constraint,
        ContextRequirements, Scheme, Type,
    },
};
use std::collections::HashMap;

impl Engine<'_> {
    pub(super) fn install_nominal_contexts(
        &mut self,
        program: &Program,
        provisional: &ContextRequirements,
    ) -> R<()> {
        if program.context_instances.is_empty() {
            return Ok(());
        }
        let methods: HashMap<_, _> = program
            .defs
            .iter()
            .filter_map(|stmt| match stmt {
                Stmt::Def { name, .. } => Some((name.as_str(), stmt)),
                _ => None,
            })
            .collect();
        // Each nominal type has one source payload position. Map supplies it
        // first; a standalone Fold can also designate the varying argument.
        for family in [ContextMethod::Map, ContextMethod::Fold] {
            for declaration in &program.context_instances {
                if !declaration.methods.iter().any(|(role, _)| *role == family) {
                    continue;
                }
                self.start = declaration.start;
                let owner = self
                    .schema_id(&declaration.owner)
                    .cloned()
                    .ok_or_else(|| self.err("context owner must be a generic nominal type"))?;
                let arity = self.nominal_arities.get(&owner).copied().unwrap_or(0);
                if let Some(&prior) = self.result.nominal_payload_positions.get(&owner) {
                    if family == ContextMethod::Map {
                        return Err(self.err("duplicate Functor declaration for this nominal type"));
                    }
                    if declaration
                        .payload
                        .is_some_and(|supplied| supplied != prior)
                    {
                        return Err(self.err(
                            "context payload position must agree with its Functor declaration",
                        ));
                    }
                    continue;
                }
                let kinded = self.result.nominal_constructor_positions.get(&owner);
                let position = declaration
                    .payload
                    .or_else(|| (arity == 1).then_some(0))
                    .filter(|position| {
                        *position < arity && !kinded.is_some_and(|slots| slots.contains(position))
                    })
                    .ok_or_else(|| {
                        self.err(if family == ContextMethod::Map {
                            "a multi-parameter Functor must designate a valid payload position"
                        } else {
                            "a multi-parameter Foldable must designate a valid payload position"
                        })
                    })?;
                self.result
                    .nominal_payload_positions
                    .insert(owner, position);
            }
        }
        let mut requirements = ContextRequirements::new();
        for declaration in &program.context_instances {
            self.start = declaration.start;
            let owner = self
                .schema_id(&declaration.owner)
                .cloned()
                .filter(|owner| {
                    self.nominal_arities
                        .get(owner)
                        .is_some_and(|&arity| arity > 0)
                })
                .ok_or_else(|| self.err("context owner must be a generic nominal type"))?;
            if declaration.ordered_effect {
                continue;
            }
            let arity = self.nominal_arities[&owner];
            let position = self.result.nominal_payload_positions.get(&owner).copied();
            if let Some(supplied) = declaration.payload {
                if Some(supplied) != position {
                    return Err(self
                        .err("context payload position must agree with its Functor declaration"));
                }
            }
            // Existing hierarchy checks diagnose missing declarations. Keep
            // unary legacy templates eligible for that specific diagnostic.
            let position = position.unwrap_or(0);
            for (role, name) in &declaration.methods {
                let method = *methods
                    .get(name.as_str())
                    .ok_or_else(|| self.err("missing nominal context method"))?;
                let Stmt::Def {
                    params,
                    param_types,
                    result_type,
                    start,
                    ..
                } = method
                else {
                    unreachable!("method index only contains definitions")
                };
                let expected = match role {
                    ContextMethod::Map => "(~a -> ~b) -> T[~a] -> T[~b] for distinct ~a and ~b",
                    ContextMethod::Pure => "~a -> T[~a]",
                    ContextMethod::Apply => "T[~a -> ~b] -> T[~a] -> T[~b] for distinct ~a and ~b",
                    ContextMethod::Bind => "(~a -> T[~b]) -> T[~a] -> T[~b] for distinct ~a and ~b",
                    ContextMethod::Fold => "(~b -> ~a -> ~b) -> ~b -> T[~a] -> ~b",
                    ContextMethod::Traverse => {
                        "(~a -> ~m[~b]) -> T[~a] -> ~m[T[~b]] | traversal ~m"
                    }
                };
                let conditional = self
                    .result
                    .nominal_constructor_positions
                    .contains_key(&owner);
                let invalid = format!(
                    "{} needs an explicit {}signature {expected}, keeping any independently quantified fixed arguments unchanged",
                    role.name(),
                    if *role == ContextMethod::Traverse || conditional { "" } else { "unqualified " }
                );
                if params.len() != role.arity()
                    || param_types.iter().any(Option::is_none)
                    || result_type.is_none()
                    || (*role != ContextMethod::Traverse
                        && !conditional
                        && self.qualifiers.contains_key(start))
                {
                    return Err(self.err(invalid));
                }
                let signature = self.signature(params, param_types, result_type.as_ref(), false)?;
                let mut vars = signature
                    .explicit
                    .values()
                    .filter_map(|v| match *v {
                        AnnotationVariable::Type(id) | AnnotationVariable::Constructor(id) => {
                            Some(id)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                vars.sort_unstable();
                let mut scheme = Scheme::mono(function(signature.args.into_iter(), signature.out));
                scheme.vars = vars;
                let qualifiers = self.qualifiers.get(start);
                let infer = qualifiers.is_some_and(Vec::is_empty);
                for (class, name) in qualifiers.into_iter().flatten() {
                    let Some(AnnotationVariable::Constructor(head)) = signature.explicit.get(name)
                    else {
                        return Err(self.err(&invalid));
                    };
                    let class = Class::parse(class)
                        .filter(|class| class.contextual().is_some())
                        .ok_or_else(|| self.err(&invalid))?;
                    scheme.constraints.push(Constraint {
                        class,
                        ty: Class::constructor_obligation(*head),
                    });
                }
                if infer && *role == ContextMethod::Traverse {
                    // A provisional registration only checks the role's
                    // shape; the checked body must provide ordered evidence.
                    let Type::Fun(_, rest) = &scheme.ty else {
                        return Err(self.err(&invalid));
                    };
                    let Type::Fun(_, output) = rest.as_ref() else {
                        return Err(self.err(&invalid));
                    };
                    let Type::ApplyCtor(head, _) = output.as_ref() else {
                        return Err(self.err(&invalid));
                    };
                    scheme.constraints.push(Constraint {
                        class: Class::TraversalEffect,
                        ty: Class::constructor_obligation(*head),
                    });
                }
                if !valid_nominal_context_scheme(
                    &owner,
                    arity,
                    position,
                    self.result.nominal_constructor_positions.get(&owner),
                    *role,
                    &scheme,
                ) {
                    return Err(self.err(invalid));
                }
                let needs = nominal_context_requirements(
                    position,
                    self.result.nominal_constructor_positions.get(&owner),
                    *role,
                    &scheme,
                )
                .expect("validated contextual scheme");
                let key = (owner.clone(), *role);
                requirements.insert(
                    key.clone(),
                    if infer {
                        provisional.get(&key).cloned().unwrap_or_default()
                    } else {
                        needs
                    },
                );
                let symbol = self
                    .resolver
                    .declaration(method)
                    .ok_or_else(|| self.err("missing lexical context method identity"))?;
                if self
                    .result
                    .contextual_methods
                    .insert((owner.clone(), *role), symbol)
                    .is_some()
                {
                    return Err(self.err(if *role == ContextMethod::Map {
                        "duplicate Functor declaration for this nominal type"
                    } else {
                        "duplicate contextual method for this nominal type"
                    }));
                }
            }
        }
        for ((owner, role), symbol) in &self.result.contextual_methods {
            if *role == ContextMethod::Traverse
                && [ContextMethod::Map, ContextMethod::Fold]
                    .iter()
                    .any(|method| {
                        !self
                            .result
                            .contextual_methods
                            .contains_key(&(owner.clone(), *method))
                    })
            {
                self.start = self.resolver.symbol(*symbol).start;
                return Err(self.err("nominal Traversable requires Functor and Foldable declarations for the same type"));
            }
            if *role == ContextMethod::Pure
                && !self
                    .result
                    .contextual_methods
                    .contains_key(&(owner.clone(), ContextMethod::Map))
            {
                self.start = self.resolver.symbol(*symbol).start;
                return Err(self
                    .err("nominal Applicative requires a Functor declaration for the same type"));
            }
            if *role == ContextMethod::Bind
                && ![
                    ContextMethod::Map,
                    ContextMethod::Pure,
                    ContextMethod::Apply,
                ]
                .iter()
                .all(|&needed| {
                    self.result
                        .contextual_methods
                        .contains_key(&(owner.clone(), needed))
                })
            {
                self.start = self.resolver.symbol(*symbol).start;
                return Err(
                    self.err("nominal Monad requires an Applicative declaration for the same type")
                );
            }
        }
        for declaration in program
            .context_instances
            .iter()
            .filter(|d| d.ordered_effect)
        {
            self.start = declaration.start;
            let owner = self
                .schema_id(&declaration.owner)
                .cloned()
                .ok_or_else(|| self.err("unknown ordered traversal owner"))?;
            if self.result.nominal_payload_positions.get(&owner) != Some(&0)
                || ![
                    ContextMethod::Map,
                    ContextMethod::Pure,
                    ContextMethod::Apply,
                ]
                .iter()
                .all(|role| {
                    self.result
                        .contextual_methods
                        .contains_key(&(owner.clone(), *role))
                })
            {
                return Err(self.err("ordered traversal requires a separate explicit Applicative for the same unary owner"));
            }
            let carrier = self.result.schema_params.get(&owner)
                .zip(self.schemas.get(&owner))
                .and_then(|(params, row)| OrderedEffectCarrier::of_record(params, row))
                .ok_or_else(|| self.err("ordered traversal requires one value field containing the payload in Optional or Action"))?;
            if self.result.ordered_effects.insert(owner, carrier).is_some() {
                return Err(self.err("duplicate ordered traversal declaration"));
            }
        }
        let capabilities = std::sync::Arc::make_mut(&mut self.cx.capabilities);
        capabilities.register_ordered_effects(self.result.ordered_effects.keys().cloned());
        capabilities.register_context_methods(self.result.contextual_methods.keys().cloned());
        capabilities.register_nominal_payloads(self.result.nominal_payload_positions.clone());
        for ((owner, role), needs) in requirements {
            capabilities.register_context_requirements(owner, role, needs);
        }
        Ok(())
    }

    pub(super) fn validate_nominal_contexts(&self) -> R<ContextRequirements> {
        let mut inferred = ContextRequirements::new();
        for ((owner, role), id) in &self.result.contextual_methods {
            let start = self.resolver.symbol(*id).start;
            let position = self.result.nominal_payload_positions[owner];
            let slots = self.result.nominal_constructor_positions.get(owner);
            let error = || {
                let mut error = self.err("the checked nominal context method is not polymorphic at its declared signature");
                error.start = start;
                error.end = start;
                error
            };
            let scheme = self.result.bindings.get(id).ok_or_else(error)?;
            if !valid_nominal_context_scheme(
                owner,
                self.nominal_arities[owner],
                position,
                slots,
                *role,
                scheme,
            ) {
                return Err(error());
            }
            let needs = nominal_context_requirements(position, slots, *role, scheme)
                .expect("validated contextual scheme");
            if self.qualifiers.get(&start).is_some_and(Vec::is_empty) {
                inferred.insert((owner.clone(), *role), needs);
            } else if self
                .cx
                .capabilities
                .context_requirements(owner, *role)
                .map_or(!needs.is_empty(), |declared| *declared != needs)
            {
                return Err(error());
            }
        }
        Ok(inferred)
    }

    pub(super) fn require_nominal_role(&mut self, role: ContextMethod, ty: &Type) -> R<()> {
        let ty = self.resolve(ty)?;
        let (owner, args) = ty
            .nominal_parts()
            .ok_or_else(|| self.err("expected nominal contextual owner"))?;
        let mut leaves = Vec::new();
        self.cx
            .capabilities
            .nominal_role_obligations(owner, role, args, &mut leaves)
            .map_err(|why| self.err(why))?;
        for constraint in leaves {
            self.req(constraint.class, &constraint.ty)?;
        }
        Ok(())
    }
}
