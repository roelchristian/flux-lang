//! A finite lexical evidence lane for closed-result named calls. Matching an
//! erased callable type cannot select a body or admit an open constructor.
use super::*;
use crate::types::Class;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CallWitness {
    Optional,
    Sequence,
    /// The exact constructor slot of the source caller, not a value probe.
    Lexical(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EvidenceSite {
    pub(crate) function: FunctionId,
    pub(crate) body: ExprId,
    pub(crate) head: u32,
    pub(crate) witness: CallWitness,
}

#[derive(Clone, Copy)]
struct Owner {
    origin: Origin,
    body: ExprId,
    head: u32,
}

#[derive(Default)]
pub(super) struct CallEvidence {
    named: HashMap<SymbolId, Owner>,
    closures: HashMap<ExprId, Owner>,
}

impl CallEvidence {
    pub(super) fn covers_contract(&self, def: &Definition, strict: bool) -> bool {
        def.scheme.constraints.is_empty()
            || self.has_named(def.symbol)
            || constructor_evidence::definition(def).is_some()
            || strict && scalar_evidence::definition(def)
    }

    pub(super) fn admit(source: &HirProgram, imported_startup: bool, strict: bool) -> Option<Self> {
        if strict {
            super::super::validate::scalar_callable_instances(source).ok()?;
        }
        let mut lane = Self::default();
        for (group, defs) in source.groups.iter().enumerate() {
            for (slot, def) in defs.iter().enumerate() {
                // Complete images bind constructor authority through ordinary
                // generic calls. Keep the specialized witness lane for Preview,
                // where contextual injection is limited to native constructors.
                if def.scheme.constraints.is_empty()
                    || strict
                        && (scalar_evidence::definition(def)
                            || scalar_evidence::value_definition(source, def)
                            || constructor_evidence::definition(def).is_some())
                {
                    continue;
                }
                let origin = Origin::Named {
                    group: u32::try_from(group).ok()?,
                    slot: u32::try_from(slot).ok()?,
                };
                let Some((head, returns_callable)) = Self::signature(source, def) else {
                    // Functor execution has a separate independently checked
                    // source scope and ordinary invocation protocol.
                    constructor_evidence::definition(def)?;
                    continue;
                };
                let owner = Owner {
                    origin,
                    body: def.body,
                    head,
                };
                if lane.named.insert(def.symbol, owner).is_some() {
                    return None;
                }
                if returns_callable {
                    // No alias, branch, terminal kernel or foreign source may
                    // supply the evidence-bearing closure in this first lane.
                    let node = source.arena.get(def.body.0)?;
                    let ExprKind::Closure { formals, body } = &node.kind else {
                        return None;
                    };
                    let descriptor = source.callable_descriptor(*body)?;
                    if formals.len() != 1
                        || descriptor.formals.as_ref() != formals.as_slice()
                        || descriptor.declared != node.ty
                        || descriptor.open_rows
                        || descriptor.shape_contract.is_some()
                        || lane
                            .closures
                            .insert(
                                def.body,
                                Owner {
                                    origin: Origin::Anonymous(def.body),
                                    body: *body,
                                    head,
                                },
                            )
                            .is_some()
                    {
                        return None;
                    }
                }
            }
        }
        // Every use of an enrolled declaration must go through a verified
        // explicit direct call; its returned closed closure is separate.
        if !lane.named.is_empty()
            && (imported_startup
                || source.arena.iter().any(|node| {
                    matches!(&node.kind, ExprKind::Load(symbol)
                        | ExprKind::Reference(Target::Symbol(symbol))
                        if lane.named.contains_key(symbol))
                }))
        {
            return None;
        }
        Some(lane)
    }

    fn signature(source: &HirProgram, def: &Definition) -> Option<(u32, bool)> {
        let [head] = def.scheme.vars.as_slice() else {
            return None;
        };
        let [constraint] = def.scheme.constraints.as_slice() else {
            return None;
        };
        if constraint.class != Class::Applicative
            || !matches!(&constraint.ty, Type::ApplyCtor(id, item)
                if id == head && **item == Type::Prim(Prim::Unit))
            || !def.scheme.row_lacks.is_empty()
            || def.formals.is_empty()
            || def.formals.len() > 8
        {
            return None;
        }
        let descriptor = source.callable_descriptor(def.body)?;
        if descriptor.formals.as_ref() != def.formals.as_slice()
            || descriptor.declared != def.scheme.ty
            || descriptor.open_rows
            || descriptor.shape_contract.is_some()
            || source.action_effect_contracts().contains_key(&def.symbol)
        {
            return None;
        }
        let mut found = false;
        let mut ty = &def.scheme.ty;
        for _ in &def.formals {
            let Type::Fun(input, rest) = ty else {
                return None;
            };
            if matches!(input.as_ref(), Type::ApplyCtor(id, item)
                if id == head && scalar(item).is_some())
            {
                found = true;
            } else if scalar(input).is_none() {
                return None;
            }
            ty = rest;
        }
        if !found || ty != &source.arena.get(def.body.0)?.ty {
            return None;
        }
        let returns_callable = matches!(ty, Type::Fun(input, result)
            if scalar(input).is_some() && scalar(result).is_some());
        (scalar(ty).is_some() || returns_callable).then_some((*head, returns_callable))
    }

    pub(super) fn has_named(&self, symbol: SymbolId) -> bool {
        self.named.contains_key(&symbol)
    }

    pub(super) fn owner_head(
        &self,
        source: &HirProgram,
        origin: Origin,
        body: ExprId,
    ) -> Option<u32> {
        let owner = match origin {
            Origin::Named { .. } => self.named.get(&origin.definition(source)?.symbol)?,
            Origin::Anonymous(expr) => self.closures.get(&expr)?,
            _ => return None,
        };
        (owner.origin == origin && owner.body == body).then_some(owner.head)
    }

    pub(super) fn site(
        &self,
        source: &HirProgram,
        id: ExprId,
        caller: (Origin, ExprId),
        target: (Origin, FunctionId),
    ) -> Option<EvidenceSite> {
        let node = source.arena.get(id.0)?;
        let ExprKind::Call(Target::Symbol(symbol), operands) = &node.kind else {
            return None;
        };
        let owner = self.named.get(symbol)?;
        let def = target.0.definition(source)?;
        if owner.origin != target.0
            || owner.body != def.body
            || def.symbol != *symbol
            || operands.len() != def.formals.len()
            || node.lift_mode.is_some()
        {
            return None;
        }
        let mut declared = &def.scheme.ty;
        let mut inst = node.callee_type.as_ref()?;
        let mut witness = None;
        for operand in operands {
            let (Type::Fun(formal, rest), Type::Fun(input, instantiated)) = (declared, inst) else {
                return None;
            };
            if **input != source.arena.get(operand.0)?.ty {
                return None;
            }
            if let Type::ApplyCtor(head, item) = formal.as_ref() {
                if *head != owner.head {
                    return None;
                }
                let required = match input.as_ref() {
                    Type::Optional(value) if value == item => CallWitness::Optional,
                    Type::Seq(value) if value == item => CallWitness::Sequence,
                    Type::ApplyCtor(head, value)
                        if value == item
                            && self.owner_head(source, caller.0, caller.1) == Some(*head) =>
                    {
                        CallWitness::Lexical(*head)
                    }
                    _ => return None,
                };
                if witness.replace(required).is_some_and(|old| old != required) {
                    return None;
                }
            } else if formal != input {
                return None;
            }
            declared = rest;
            inst = instantiated;
        }
        if declared != inst || *inst != node.ty {
            return None;
        }
        Some(EvidenceSite {
            function: target.1,
            body: owner.body,
            head: owner.head,
            witness: witness?,
        })
    }
}
