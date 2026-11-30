//! Constraint enforcement, nominal capability evidence, and inference diagnostics.
use super::{Engine, InferError, InferErrorKind, R};
use crate::types::{Class, NominalId, Type};
impl Engine<'_> {
    pub(super) fn err(&self, text: impl Into<String>) -> InferError {
        self.make_error(InferErrorKind::TypeError, text)
    }

    pub(super) fn unsupported(&self, text: impl Into<String>) -> InferError {
        self.make_error(InferErrorKind::Unsupported, text)
    }

    fn make_error(&self, kind: InferErrorKind, text: impl Into<String>) -> InferError {
        InferError {
            kind,
            start: self.start,
            end: self
                .active
                .as_ref()
                .filter(|s| s.start == self.start)
                .map_or(self.start, |s| s.end),
            expected: None,
            actual: None,
            constraint: None,
            message: text.into(),
        }
    }

    fn error_conflict(&self, actual: &Type, expected: &Type) -> Option<(Type, Type)> {
        match (actual, expected) {
            (Type::Action(x), Type::Action(y)) => self.error_conflict(x, y),
            (Type::Result(_, a), Type::Result(_, b))
                if a != b && self.free_vars(a).is_empty() && self.free_vars(b).is_empty() =>
            {
                Some((a.as_ref().clone(), b.as_ref().clone()))
            }
            _ => None,
        }
    }

    pub(super) fn incompatible(&self, actual: &Type, expected: &Type) -> InferError {
        let mut e = self.err(format!(
            "incompatible error type: expected {expected}, found {actual}"
        ));
        e.kind = InferErrorKind::IncompatibleError;
        e.expected = Some(expected.to_string());
        e.actual = Some(actual.to_string());
        e
    }

    pub(super) fn unify(&mut self, x: &Type, y: &Type) -> R<()> {
        let left = self.resolve(x)?;
        let right = self.resolve(y)?;
        let action_result = matches!((&left, &right), (Type::Action(a), Type::Action(b))
            if matches!(a.as_ref(), Type::Result(..))
                && !matches!(b.as_ref(), Type::Result(..) | Type::ApplyCtor(..) | Type::Var(_) | Type::Never));
        if action_result
            || (matches!(left, Type::Result(..))
                && !matches!(
                    right,
                    Type::Result(..) | Type::ApplyCtor(..) | Type::Var(_) | Type::Never
                ))
        {
            let mut e = self.err(format!(
                "a fallible result cannot be used as {right} without handling its error"
            ));
            e.kind = InferErrorKind::ResultNeedsHandling;
            e.expected = Some(right.to_string());
            e.actual = Some(left.to_string());
            return Err(e);
        }
        let error_conflict = if self.saw_result {
            self.error_conflict(&left, &right)
        } else {
            None
        };
        self.cx
            .unify_committing_resolved(x, y, &left, &right)
            .map_err(|e| match error_conflict {
                Some((actual, expected)) => self.incompatible(&actual, &expected),
                None => {
                    let mut failure = self.err(e);
                    if left != right {
                        failure.actual = Some(left.to_string());
                        failure.expected = Some(right.to_string());
                    }
                    failure
                }
            })?;
        self.relations.wake_after_unify(&self.cx, &left, &right);
        Ok(())
    }

    pub(super) fn req(&mut self, c: Class, t: &Type) -> R<()> {
        let resolved = self.resolve(t)?;
        self.cx.require(c, t).map_err(|e| {
            let mut failure = self.err(e);
            failure.actual = Some(resolved.to_string());
            failure.constraint = Some(format!("{c} {resolved}"));
            failure
        })
    }

    pub(super) fn install_capabilities(&mut self, owners: impl IntoIterator<Item = NominalId>) {
        use crate::types::CapabilityMember;
        use std::collections::BTreeMap;
        let mut group = BTreeMap::new();
        for id in owners {
            if let Some(row) = self.schemas.get(&id) {
                group.insert(
                    id.clone(),
                    vec![CapabilityMember {
                        params: self.result.schema_params[&id].clone(),
                        parts: row.fields.clone(),
                    }],
                );
            } else if let Some(constructors) = self.sums.get(&id) {
                let members = constructors
                    .iter()
                    .map(|c| CapabilityMember {
                        params: self
                            .result
                            .constructor_parameters(*c)
                            .expect("checked constructor signature"),
                        parts: self.result.constructors[c]
                            .payload
                            .iter()
                            .cloned()
                            .map(|t| (self.resolver.symbol(*c).name.clone(), t))
                            .collect(),
                    })
                    .collect();
                group.insert(id, members);
            }
        }
        if !group.is_empty() {
            std::sync::Arc::make_mut(&mut self.cx.capabilities).extend(group);
        }
    }
}
