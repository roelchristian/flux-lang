//! Closed ownership of an indirectly applied value. A matching type alone
//! does not authorize transfer into a body. Derive a bounded source chain from
//! the independently admitted immutable bindings, not an emitter-picked ID.
use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CallableFlow {
    pub(super) body: ExprId,
    pub(super) bound: u16,
    pub(super) arity: u16,
}

#[derive(Default)]
pub(super) struct CapturaBindings {
    definitions: HashMap<SymbolId, ExprId>,
    values: HashMap<SymbolId, ExprId>,
}

impl CapturaBindings {
    pub(super) fn new(source: &HirProgram, enabled: bool) -> Self {
        let mut result = Self::default();
        if !enabled {
            return result;
        }
        for definition in source.groups.iter().flatten() {
            result.definition(definition);
        }
        for scope in &source.arena {
            match &scope.kind {
                ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } => {
                    for step in steps {
                        match step {
                            Step::Define(def) => result.definition(def),
                            Step::Evaluate {
                                binding: Some(symbol),
                                body,
                            } => {
                                result.values.insert(*symbol, *body);
                            }
                            Step::Evaluate { binding: None, .. } => {}
                        }
                    }
                }
                _ => {}
            }
        }
        result
    }

    fn definition(&mut self, def: &Definition) {
        if def.formals.is_empty() {
            self.values.insert(def.symbol, def.body);
        } else {
            self.definitions.insert(def.symbol, def.body);
        }
    }

    pub(super) fn flow(&self, source: &HirProgram, id: ExprId) -> Option<CallableFlow> {
        // Every admitted binding has immutable identity. A forward alias can
        // still fault at its authored read; this only describes a successful
        // load. Limit recursion even for cyclic or deep lexical alias chains.
        self.follow(source, id, 32)
    }

    fn follow(&self, source: &HirProgram, id: ExprId, fuel: u8) -> Option<CallableFlow> {
        let fuel = fuel.checked_sub(1)?;
        let node = source.node(id);
        let flow = |body| {
            let descriptor = source.callable_descriptor(body)?;
            if descriptor.shape_contract.is_some() || descriptor.open_rows {
                return None;
            }
            Some(CallableFlow {
                body,
                bound: 0,
                arity: u16::try_from(descriptor.formals.len()).ok()?,
            })
        };
        match &node.kind {
            ExprKind::Closure { body, .. } => flow(*body),
            ExprKind::Reference(Target::Symbol(symbol)) => flow(*self.definitions.get(symbol)?),
            ExprKind::Load(symbol) => self.follow(source, *self.values.get(symbol)?, fuel),
            ExprKind::Call(Target::Builtin(CoreOp::Apply), args) => {
                let &[callee, _] = args.as_slice() else {
                    return None;
                };
                let mut target = self.follow(source, callee, fuel)?;
                target.bound = target.bound.checked_add(1)?;
                (target.bound < target.arity).then_some(target)
            }
            _ => None,
        }
    }
}
