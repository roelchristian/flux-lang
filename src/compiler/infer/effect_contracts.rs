//! Admit explicit root action effect templates before ordinary type inference.
use super::{Engine, R};
use crate::{
    hir::{EffectContract, EffectContractKind},
    parser::{Program, Stmt, TypeAnnotationKind as K},
};
use std::collections::HashSet;

impl Engine<'_> {
    pub(super) fn install_effect_contracts(&mut self, program: &Program) -> R<()> {
        for stmt in &program.defs {
            let Stmt::Def {
                params,
                param_types,
                result_type,
                ..
            } = stmt
            else {
                continue;
            };

            // Only direct formal slots can bind effect variables. The
            // payload itself remains an ordinary type and cannot introduce
            // nested effect qualifiers.
            let mut input_rows = Vec::new();
            let mut bound = HashSet::new();
            for (index, input) in param_types.iter().take(params.len()).enumerate() {
                let Some(annotation) = input else { continue };
                let (K::EffectAction(row, _) | K::EffectComposedAction(row, _)) = &annotation.kind
                else {
                    continue;
                };
                if row.variables.is_empty() {
                    // Closed effect rows in parameters remain unsupported
                    // and will be rejected by ordinary annotation checking.
                    continue;
                }
                self.start = annotation.span.start;
                let [name] = row.variables.as_slice() else {
                    return Err(self.err(
                        "an action parameter must bind exactly one whole effect row variable",
                    ));
                };
                if !matches!(annotation.kind, K::EffectAction(..)) || !row.capabilities.is_empty() {
                    return Err(self.err(
                        "an effect row parameter must be plain !{~row} with no fixed capabilities",
                    ));
                }
                if !bound.insert(name.as_str()) {
                    return Err(self.err(format!(
                        "effect row variable ~{name} is bound by more than one action parameter"
                    )));
                }
                if input_rows.is_empty() {
                    input_rows.resize(params.len(), None);
                }
                input_rows[index] = Some(name.clone());
            }
            let result = match result_type.as_ref().map(|ann| &ann.kind) {
                Some(K::EffectAction(row, _)) => Some((row, EffectContractKind::Plain)),
                Some(K::EffectComposedAction(row, payload)) => {
                    let kind = match payload.kind {
                        K::Optional(_) => EffectContractKind::Optional,
                        K::Result(_, _) => EffectContractKind::Fallible,
                        _ => {
                            return Err(self.err(
                                "composed action type requires an Optional or Result payload",
                            ));
                        }
                    };
                    Some((row, kind))
                }
                _ => None,
            };
            let Some((row, kind)) = result else {
                if !bound.is_empty() {
                    if let Some(annotation) = result_type {
                        self.start = annotation.span.start;
                    }
                    return Err(self.err(
                        "effect row parameters require an explicitly annotated Action result with an effect bound",
                    ));
                }
                continue;
            };
            self.start = result_type
                .as_ref()
                .expect("annotated action result")
                .span
                .start;
            if let Some(name) = row
                .variables
                .iter()
                .find(|name| !bound.contains(name.as_str()))
            {
                return Err(self.err(format!("unbound action effect row variable ~{name}")));
            }
            let contract = if row.variables.is_empty() && bound.is_empty() {
                EffectContract::parse(&row.capabilities, kind)
            } else {
                EffectContract::parse_open(row, kind, &input_rows)
            }
            .map_err(|message| self.err(message))?;
            let id = self
                .resolver
                .declaration(stmt)
                .ok_or_else(|| self.err("missing effect declaration identity"))?;
            self.result.effect_contracts.insert(id, contract);
        }
        Ok(())
    }
}
