//! A nominal Functor binds a source callable's own rank-one signature.
use super::{function, AnnotationVariable, Engine, R};
use crate::{
    parser::{Program, Stmt},
    types::{valid_nominal_map_scheme, Scheme},
};
use std::collections::HashMap;

impl Engine<'_> {
    pub(super) fn install_nominal_functors(&mut self, program: &Program) -> R<()> {
        if program.functors.is_empty() {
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
        for declaration in &program.functors {
            self.start = declaration.start;
            let owner = self
                .schema_id(&declaration.owner)
                .cloned()
                .filter(|owner| self.nominal_arities.get(owner) == Some(&1))
                .ok_or_else(|| self.err("functor owner must be a unary nominal type"))?;
            let method = *methods
                .get(declaration.method.as_str())
                .ok_or_else(|| self.err("missing nominal functor method"))?;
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
            let invalid = "map needs an explicit unqualified signature (~a -> ~b) -> T[~a] -> T[~b] for distinct ~a and ~b";
            if params.len() != 2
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
            if !valid_nominal_map_scheme(&owner, &scheme) {
                return Err(self.err(invalid));
            }
            let symbol = self
                .resolver
                .declaration(method)
                .ok_or_else(|| self.err("missing lexical functor method identity"))?;
            if self.result.functor_methods.insert(owner, symbol).is_some() {
                return Err(self.err("duplicate Functor declaration for this nominal type"));
            }
        }
        std::sync::Arc::make_mut(&mut self.cx.capabilities)
            .register_functors(self.result.functor_methods.keys().cloned());
        Ok(())
    }

    pub(super) fn validate_nominal_functors(&mut self) -> R<()> {
        for (owner, id) in &self.result.functor_methods {
            if !self
                .result
                .bindings
                .get(id)
                .is_some_and(|scheme| valid_nominal_map_scheme(owner, scheme))
            {
                self.start = self.resolver.symbol(*id).start;
                return Err(self.err("the checked nominal functor method is not polymorphic at its declared signature"));
            }
        }
        Ok(())
    }
}
