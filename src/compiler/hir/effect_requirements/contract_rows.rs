//! Admission of annotation metadata into scoped row proofs. Names do not
//! identify variables across definitions; the checked root symbol does.
use super::{
    rows::{EffectOwner, EffectRow, EffectScope, VAR_LIMIT},
    EffectContractKind, EffectSet, LABELS,
};
use crate::{resolve::SymbolId, types::Type};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::compiler::hir) struct ActionRowSpec {
    fixed: EffectSet,
    kind: EffectContractKind,
    inputs: Vec<Option<String>>,
    result: Vec<String>,
}

pub(super) struct AdmittedActionRows {
    pub(super) scope: EffectScope,
    pub(super) formals: Vec<Option<EffectRow>>,
    pub(super) result: EffectRow,
}

impl ActionRowSpec {
    pub(super) fn new(
        fixed: EffectSet,
        inputs: &[Option<String>],
        result: &[String],
        kind: EffectContractKind,
    ) -> Result<Self, String> {
        let mut result = result.to_vec();
        result.sort_unstable();
        let spec = Self {
            fixed,
            kind,
            inputs: inputs.to_vec(),
            result,
        };
        spec.validate_names()?;
        Ok(spec)
    }

    fn validate_names(&self) -> Result<(), String> {
        let mut vars: Vec<&str> = Vec::new();
        for name in self.inputs.iter().flatten() {
            if vars.len() == VAR_LIMIT {
                return Err("too many quantified action effect row variables".into());
            }
            if !crate::lexer::is_ident(name) {
                return Err("invalid quantified action effect row variable".into());
            }
            if vars.contains(&name.as_str()) {
                return Err(format!(
                    "action effect row variable `~{name}` must bind exactly one parameter"
                ));
            }
            vars.push(name);
        }
        if vars.is_empty() {
            return Err(
                "a quantified action effect contract requires a row variable parameter".into(),
            );
        }
        if self.result.len() > vars.len() || self.result.windows(2).any(|w| w[0] >= w[1]) {
            return Err("invalid or repeated action effect row result variable".into());
        }
        for name in &self.result {
            if !vars.contains(&name.as_str()) {
                return Err(format!(
                    "unbound result action effect row variable `~{name}`"
                ));
            }
        }
        Ok(())
    }

    pub(super) fn agrees(&self, fixed: EffectSet, kind: EffectContractKind) -> bool {
        self.fixed == fixed && self.kind == kind
    }

    pub(super) fn parameter_rows(&self) -> impl Iterator<Item = (usize, String)> + '_ {
        self.inputs
            .iter()
            .enumerate()
            .filter_map(|(index, row)| row.as_ref().map(|name| (index + 1, name.clone())))
    }

    pub(super) fn result_labels(&self) -> impl Iterator<Item = String> + '_ {
        self.result.iter().map(|name| format!("~{name}"))
    }

    /// Independently admits the HIR metadata and instantiates its lexical
    /// identity. This proves well-formedness, not the effects of the body.
    pub(super) fn admit(
        &self,
        owner: SymbolId,
        formal_count: usize,
        scheme_ty: &Type,
    ) -> Result<AdmittedActionRows, String> {
        if self.inputs.len() != formal_count {
            return Err("quantified action effect contract disagrees with checked arity".into());
        }
        self.validate_names()?;
        let mask = LABELS.iter().fold(0, |mask, (_, cap)| mask | *cap as u16);
        if self.fixed.0 & !mask != 0 {
            return Err("unknown fixed action effect capability in checked contract".into());
        }
        let invalid = |error| format!("invalid quantified action effect row: {error:?}");
        let scope = EffectScope::new(
            EffectOwner::new(owner.0),
            self.inputs.iter().flatten().count(),
        )
        .map_err(invalid)?;
        let mut formals = Vec::with_capacity(formal_count);
        let mut vars = Vec::new();
        let mut ty = scheme_ty;
        for entry in &self.inputs {
            let Type::Fun(arg, rest) = ty else {
                return Err(
                    "quantified action effect contract lacks its checked parameter type".into(),
                );
            };
            ty = rest;
            if let Some(name) = entry {
                if !matches!(arg.as_ref(), Type::Action(_)) {
                    return Err(
                        "quantified action effect row parameter must be a plain Action".into(),
                    );
                }
                let row = EffectRow::variable(scope, scope.var(vars.len()).map_err(invalid)?)
                    .map_err(invalid)?;
                vars.push((name, row.clone()));
                formals.push(Some(row));
            } else {
                formals.push(None);
            }
        }
        if !self.kind.admits(ty) {
            return Err(
                "quantified action effect row result disagrees with checked action kind".into(),
            );
        }
        let mut result = EffectRow::from_mask(self.fixed.0);
        for name in &self.result {
            let (_, row) = vars
                .iter()
                .find(|(key, _)| *key == name)
                .ok_or_else(|| format!("unbound result action effect row variable `~{name}`"))?;
            result = result.union(row, scope).map_err(invalid)?;
        }
        Ok(AdmittedActionRows {
            scope,
            formals,
            result,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hir::EffectContract, parser::ActionEffectRow, types::Prim};

    fn parsed(
        capabilities: &[&str],
        variables: &[&str],
        kind: EffectContractKind,
        inputs: &[Option<&str>],
    ) -> Result<EffectContract, String> {
        EffectContract::parse_open(
            &ActionEffectRow {
                capabilities: capabilities.iter().map(|label| (*label).into()).collect(),
                variables: variables.iter().map(|name| (*name).into()).collect(),
            },
            kind,
            &inputs
                .iter()
                .map(|name| name.map(str::to_owned))
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn admits_symbol_scoped_whole_rows_and_canonical_effect_labels() {
        let contract = parsed(
            &["clock", "file_read"],
            &["z", "a"],
            EffectContractKind::Plain,
            &[Some("z"), None, Some("a")],
        )
        .unwrap();
        assert_eq!(contract.labels(), ["file_read", "clock", "~a", "~z"]);
        let unit = Type::Prim(Prim::Unit);
        let action = Type::Action(Box::new(unit.clone()));
        let ty = Type::Fun(
            Box::new(action.clone()),
            Box::new(Type::Fun(
                Box::new(unit),
                Box::new(Type::Fun(Box::new(action.clone()), Box::new(action))),
            )),
        );
        let spec = contract.row_spec().unwrap();
        let first = spec.admit(SymbolId(1), 3, &ty).unwrap();
        let second = spec.admit(SymbolId(usize::MAX), 3, &ty).unwrap();
        assert!(first.formals[1].is_none());
        assert_ne!(first.result, second.result);
        let input = first.formals[0].as_ref().unwrap();
        assert_eq!(input.is_bounded_by(&first.result, first.scope), Ok(true));
        assert!(input.is_bounded_by(&second.result, first.scope).is_err());
    }

    #[test]
    fn rejects_unbound_duplicate_and_mismatched_hir_metadata() {
        let make = |vars, inputs| parsed(&[], vars, EffectContractKind::Plain, inputs);
        assert!(make(&["missing"], &[Some("e")]).is_err());
        assert!(make(&["e", "e"], &[Some("e")]).is_err());
        assert!(make(&["e"], &[Some("e"), Some("e")]).is_err());
        assert!(make(&[], &[None]).is_err());
        assert!(make(&[], &[Some("!bad")]).is_err());
        let c = make(&["e"], &[Some("e")]).unwrap();
        let spec = c.row_spec().unwrap();
        let unit = Type::Prim(Prim::Unit);
        let action = Type::Action(Box::new(unit.clone()));
        let wrong = Type::Fun(Box::new(unit), Box::new(action.clone()));
        assert!(spec.admit(SymbolId(1), 1, &wrong).is_err());
        let sound = Type::Fun(Box::new(action.clone()), Box::new(action));
        assert!(spec.admit(SymbolId(1), 2, &sound).is_err());
        let mut forged = spec.clone();
        forged.fixed = EffectSet(1 << 15);
        assert!(forged.admit(SymbolId(1), 1, &sound).is_err());
    }
}
