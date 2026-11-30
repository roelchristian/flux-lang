//! Rank-one source contracts for structural contextual methods.
use super::{Class, ConstructorHead, NominalId, Scheme, Type};
use std::collections::BTreeSet;

/// The arity and single varying position of a nominal context.
#[derive(Clone, Copy)]
pub(crate) struct PayloadSlot {
    pub(crate) arity: usize,
    pub(crate) index: usize,
}

impl PayloadSlot {
    /// Check the payload and retain the fixed parts in argument order.
    fn split<'a>(self, owner: &NominalId, ty: &'a Type) -> Option<(&'a Type, &'a [Type])> {
        let (candidate, args) = ty.nominal_parts()?;
        if candidate != owner || args.len() != self.arity {
            return None;
        }
        Some((args.get(self.index)?, args))
    }

    pub(crate) fn accepts_fold(
        self,
        owner: &NominalId,
        kinded: Option<&BTreeSet<usize>>,
        scheme: &Scheme,
    ) -> bool {
        fn check(
            slot: PayloadSlot,
            owner: &NominalId,
            kinded: Option<&BTreeSet<usize>>,
            scheme: &Scheme,
        ) -> Option<bool> {
            let (f, rest) = arrow(&scheme.ty)?;
            let (seed, rest) = arrow(rest)?;
            let (source, out) = arrow(rest)?;
            let (acc, rest) = arrow(f)?;
            let (item, next) = arrow(rest)?;
            let (source_item, source_args) = slot.split(owner, source)?;
            let (Type::Var(item_id), Type::Var(acc_id)) = (item, acc) else {
                return Some(false);
            };
            Some(
                seed == acc
                    && out == acc
                    && next == acc
                    && source_item == item
                    && precisely_quantifies(
                        scheme,
                        &[*item_id, *acc_id],
                        slot,
                        kinded,
                        source_args,
                    ),
            )
        }
        check(self, owner, kinded, scheme).unwrap_or(false)
    }

    pub(crate) fn accepts_traverse(
        self,
        owner: &NominalId,
        kinded: Option<&BTreeSet<usize>>,
        scheme: &Scheme,
        effect: Class,
    ) -> bool {
        fn check(
            slot: PayloadSlot,
            owner: &NominalId,
            kinded: Option<&BTreeSet<usize>>,
            scheme: &Scheme,
            effect: Class,
        ) -> Option<bool> {
            let (f, rest) = arrow(&scheme.ty)?;
            let (source, result) = arrow(rest)?;
            let (a, next) = arrow(f)?;
            let (Type::ApplyCtor(head, b), Type::ApplyCtor(out_head, result)) = (next, result)
            else {
                return Some(false);
            };
            let (source_item, source_args) = slot.split(owner, source)?;
            let (result_item, result_args) = slot.split(owner, result)?;
            let (Type::Var(a_id), Type::Var(b_id)) = (a, b.as_ref()) else {
                return Some(false);
            };
            Some(
                head == out_head
                    && source_item == a
                    && result_item == b.as_ref()
                    && source_args
                        .iter()
                        .zip(result_args)
                        .enumerate()
                        .all(|(index, (a, b))| index == slot.index || a == b)
                    && scheme.constraints.iter().any(|constraint| {
                        constraint.class == effect
                            && constraint.ty == Class::constructor_obligation(*head)
                    })
                    && precisely_quantifies(
                        scheme,
                        &[*a_id, *b_id, *head],
                        slot,
                        kinded,
                        source_args,
                    ),
            )
        }
        check(self, owner, kinded, scheme, effect).unwrap_or(false)
    }
}

fn arrow(ty: &Type) -> Option<(&Type, &Type)> {
    match ty {
        Type::Fun(a, b) => Some((a, b)),
        _ => None,
    }
}

fn precisely_quantifies(
    scheme: &Scheme,
    method_vars: &[u32],
    slot: PayloadSlot,
    kinded: Option<&BTreeSet<usize>>,
    source_args: &[Type],
) -> bool {
    if !scheme.row_lacks.is_empty() {
        return false;
    }
    // Fixed parameters must be independent rank-one variables. Reusing one
    // in the varying position would silently restrict the instance head.
    let mut vars = BTreeSet::new();
    if !method_vars.iter().all(|id| vars.insert(*id)) {
        return false;
    }
    for (index, arg) in source_args.iter().enumerate() {
        if index != slot.index {
            let id = match arg {
                Type::Constructor(head) if kinded.is_some_and(|slots| slots.contains(&index)) => {
                    let ConstructorHead::Var(id) = head.as_ref() else {
                        return false;
                    };
                    id
                }
                Type::Var(id) if !kinded.is_some_and(|slots| slots.contains(&index)) => id,
                _ => return false,
            };
            if !vars.insert(*id) {
                return false;
            }
        }
    }
    scheme.vars.len() == vars.len() && scheme.vars.iter().copied().eq(vars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Constraint;

    fn fun(a: Type, b: Type) -> Type {
        Type::Fun(Box::new(a), Box::new(b))
    }

    fn control() -> (NominalId, PayloadSlot) {
        (
            NominalId {
                id: 42,
                name: "specimen".into(),
            },
            PayloadSlot { arity: 3, index: 1 },
        )
    }

    fn specimen(owner: &NominalId, payload: Type, fixed_after: Type) -> Type {
        Type::Applied(owner.clone(), vec![Type::Var(0), payload, fixed_after])
    }

    #[test]
    fn fold_keeps_both_fixed_arguments_independent_of_payload_and_accumulator() {
        let (owner, slot) = control();
        let a = Type::Var(2);
        let b = Type::Var(3);
        let fold = |fixed_after| {
            fun(
                fun(b.clone(), fun(a.clone(), b.clone())),
                fun(
                    b.clone(),
                    fun(specimen(&owner, a.clone(), fixed_after), b.clone()),
                ),
            )
        };
        let mut scheme = Scheme::mono(fold(Type::Var(1)));
        scheme.vars = vec![0, 1, 2, 3];
        assert!(slot.accepts_fold(&owner, None, &scheme));
        scheme.ty = fold(a.clone());
        assert!(!slot.accepts_fold(&owner, None, &scheme));
    }

    #[test]
    fn traverse_requires_distinct_effect_head_and_preserves_fixed_arguments() {
        let (owner, slot) = control();
        let a = Type::Var(2);
        let b = Type::Var(3);
        let effect = |id, ty| Type::ApplyCtor(id, Box::new(ty));
        let traverse = |out_effect, out_fixed| {
            fun(
                fun(a.clone(), effect(4, b.clone())),
                fun(
                    specimen(&owner, a.clone(), Type::Var(1)),
                    effect(out_effect, specimen(&owner, b.clone(), out_fixed)),
                ),
            )
        };
        let mut scheme = Scheme::mono(traverse(4, Type::Var(1)));
        scheme.vars = vec![0, 1, 2, 3, 4];
        let requirement = Class::Functor; // Use a representative qualifier when checking the structural equations.
        scheme.constraints = vec![Constraint {
            class: requirement,
            ty: Class::constructor_obligation(4),
        }];
        assert!(slot.accepts_traverse(&owner, None, &scheme, requirement));
        assert!(!slot.accepts_traverse(&owner, None, &scheme, Class::Applicative));
        scheme.ty = traverse(5, Type::Var(1));
        assert!(!slot.accepts_traverse(&owner, None, &scheme, requirement));
        scheme.ty = traverse(4, Type::Var(0));
        assert!(!slot.accepts_traverse(&owner, None, &scheme, requirement));
    }
}
