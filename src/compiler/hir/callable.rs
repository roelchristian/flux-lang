//! Shared callable prototypes derived from the independently admitted arena.
use super::{Definition, EvidencePlan, ExprId, ExprKind, HirProgram};
use crate::{core::shape::Contract, resolve::SymbolId, types::Type};
use std::{collections::HashMap, rc::Rc};

/// Immutable metadata for one source callable, not an activation or evidence
/// instance. The body is a unique key after HIR tree ownership is verified.
/// No runtime environment may be stored here.
pub(crate) struct CallableDescriptor {
    pub(crate) formals: Box<[SymbolId]>,
    pub(crate) body: ExprId,
    pub(crate) declared: Type,
    pub(crate) evidence: EvidencePlan,
    pub(crate) open_rows: bool,
    pub(crate) shape_contract: Option<Contract>,
}

pub(crate) type CallableDescriptors = HashMap<ExprId, Rc<CallableDescriptor>>;

impl HirProgram {
    pub(super) fn record_callable_descriptors<'a>(
        &self,
        definitions: impl Iterator<Item = &'a Definition>,
    ) {
        let mut descriptors = CallableDescriptors::new();
        let mut include =
            |body, formals: &[SymbolId], declared: &Type, shape: Option<&Contract>| {
                let previous = descriptors.insert(
                    body,
                    Rc::new(CallableDescriptor {
                        formals: formals.into(),
                        body,
                        declared: declared.clone(),
                        evidence: EvidencePlan::checked(declared, formals.len()),
                        open_rows: contains_open_row(declared),
                        shape_contract: shape.cloned(),
                    }),
                );
                debug_assert!(previous.is_none(), "admitted bodies have unique owners");
            };
        for def in definitions.filter(|d| !d.formals.is_empty()) {
            include(
                def.body,
                &def.formals,
                &def.scheme.ty,
                self.shape_contracts(def.symbol),
            );
        }
        for node in &self.arena {
            if let ExprKind::Closure { formals, body } = &node.kind {
                include(*body, formals, &node.ty, None);
            }
        }
        *self.callable_descriptors.borrow_mut() =
            (!descriptors.is_empty()).then(|| Rc::new(descriptors));
    }

    pub(crate) fn callable_descriptors(&self) -> Option<Rc<CallableDescriptors>> {
        self.callable_descriptors.borrow().clone()
    }

    pub(crate) fn callable_descriptor(&self, body: ExprId) -> Option<Rc<CallableDescriptor>> {
        self.callable_descriptors
            .borrow()
            .as_ref()?
            .get(&body)
            .cloned()
    }
}

fn contains_open_row(ty: &Type) -> bool {
    match ty {
        Type::Record(row) => {
            row.tail.is_some() || row.fields.iter().any(|(_, ty)| contains_open_row(ty))
        }
        Type::Seq(t)
        | Type::Table(t)
        | Type::Optional(t)
        | Type::Action(t)
        | Type::ApplyCtor(_, t) => contains_open_row(t),
        Type::Dict(a, b) | Type::Fun(a, b) | Type::Result(a, b) => {
            contains_open_row(a) || contains_open_row(b)
        }
        Type::Tuple(ts) | Type::Applied(_, ts) => ts.iter().any(contains_open_row),
        Type::Constructor(head) => head.fixed_arguments().iter().any(contains_open_row),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir::{validate, ExecutionIr},
        semantic::{prepare, Mode},
    };

    #[test]
    fn callable_descriptors_are_rederived_after_raw_hir_edits() {
        let program =
            crate::parser::parse("same(a: [|z | 2]): [|z | 2] := a\nplain(x:z):z := x\n").unwrap();
        let prepared = prepare(&program, Mode::Script).unwrap();
        let mut raw = prepared.hir().clone();
        let definition = raw
            .groups
            .iter()
            .flatten()
            .find(|d| raw.shape_contracts(d.symbol).is_some())
            .expect("shaped callable");
        let body = definition.body;
        let descriptor = raw.callable_descriptor(body).unwrap();
        assert_eq!(descriptor.formals.as_ref(), definition.formals);
        assert_eq!(descriptor.declared, definition.scheme.ty);
        assert_eq!(
            descriptor.shape_contract.as_ref(),
            raw.shape_contracts(definition.symbol)
        );

        let checked = ExecutionIr::admit(&raw).unwrap();
        let next = checked.program().callable_descriptor(body).unwrap();
        assert!(!Rc::ptr_eq(&descriptor, &next));
        let span = raw.arena[body.0].span;
        raw.arena[body.0].span.start = span.end + 1;
        assert!(validate(&raw).is_err());
        assert!(raw.callable_descriptor(body).is_none());
        raw.arena[body.0].span = span;
        validate(&raw).unwrap();
        let current = raw.callable_descriptor(body).unwrap();
        assert!(!Rc::ptr_eq(&next, &current));
        assert_eq!(current.declared, descriptor.declared);
    }
}
