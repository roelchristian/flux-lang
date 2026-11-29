//! A nominal context registers each source callable's own rank-one signature.
use super::{function, AnnotationVariable, Engine, R};
use crate::{
    core::operation::ContextMethod,
    parser::{Program, Stmt},
    types::{valid_nominal_context_scheme, Scheme},
};
use std::collections::HashMap;

impl Engine<'_> {
    pub(super) fn install_nominal_contexts(&mut self, program: &Program) -> R<()> {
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
        for declaration in &program.context_instances {
            self.start = declaration.start;
            let owner = self
                .schema_id(&declaration.owner)
                .cloned()
                .filter(|owner| self.nominal_arities.get(owner) == Some(&1))
                .ok_or_else(|| self.err("context owner must be a unary nominal type"))?;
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
                };
                let invalid = format!(
                    "{} needs an explicit unqualified signature {expected}",
                    role.name()
                );
                if params.len() != role.arity()
                    || param_types.iter().any(Option::is_none)
                    || result_type.is_none()
                    || self.qualifiers.contains_key(start)
                {
                    return Err(self.err(invalid));
                }
                let signature = self.signature(params, param_types, result_type.as_ref())?;
                let mut vars = signature
                    .explicit
                    .values()
                    .filter_map(|v| match *v {
                        AnnotationVariable::Type(id) => Some(id),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                vars.sort_unstable();
                let mut scheme = Scheme::mono(function(signature.args.into_iter(), signature.out));
                scheme.vars = vars;
                if !valid_nominal_context_scheme(&owner, *role, &scheme) {
                    return Err(self.err(invalid));
                }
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
        std::sync::Arc::make_mut(&mut self.cx.capabilities)
            .register_context_methods(self.result.contextual_methods.keys().cloned());
        Ok(())
    }

    pub(super) fn validate_nominal_contexts(&mut self) -> R<()> {
        for ((owner, role), id) in &self.result.contextual_methods {
            if !self
                .result
                .bindings
                .get(id)
                .is_some_and(|scheme| valid_nominal_context_scheme(owner, *role, scheme))
            {
                self.start = self.resolver.symbol(*id).start;
                return Err(self.err("the checked nominal context method is not polymorphic at its declared signature"));
            }
        }
        Ok(())
    }
}
