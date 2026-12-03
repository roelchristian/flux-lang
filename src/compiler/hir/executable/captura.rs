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

    /// Exact action producers for the first whole-image contextual cohort.
    /// Never infer an executable owner from the type of a formal, projected
    /// value, captured result, native leaf or arbitrary callable result.
    pub(super) fn owns_action(&self, source: &HirProgram, id: ExprId, fuel: u8) -> bool {
        let Some(fuel) = fuel.checked_sub(1) else {
            return false;
        };
        match &source.node(id).kind {
            ExprKind::Block {
                suspended: true, ..
            } => PlainAction::admit(source, id).is_some(),
            ExprKind::Load(symbol) => self
                .values
                .get(symbol)
                .is_some_and(|&body| self.owns_action(source, body, fuel)),
            ExprKind::Call(Target::Builtin(CoreOp::ActionPure), args) => args.len() == 1,
            ExprKind::Call(Target::Builtin(op), args) if ContextSite::callback_op(*op) => {
                matches!(args.as_slice(), [_, child] if self.owns_action(source, *child, fuel))
            }
            ExprKind::Call(Target::Builtin(op), _) if ContextSite::leaf(*op) => {
                ContextSite::leaf_source(source, id)
            }
            _ => false,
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

impl CapturaBindings {
    /// Follow the exact reducer value after its factory and after the first
    /// unary application. A closure of the right type but unknown body is
    /// not enough to claim a fully VM-owned continuation.
    pub(super) fn seeded_flows(
        &self,
        source: &HirProgram,
        operand: ExprId,
    ) -> Option<[CallableFlow; 2]> {
        let prefix = self.follow_seeded(source, operand, 32)?;
        let element = self.apply_seeded_flow(source, prefix, 1, 32)?;
        (element.bound.checked_add(1)? == element.arity).then_some([prefix, element])
    }

    fn apply_seeded_flow(
        &self,
        source: &HirProgram,
        mut flow: CallableFlow,
        count: u16,
        fuel: u8,
    ) -> Option<CallableFlow> {
        flow.bound = flow.bound.checked_add(count)?;
        match flow.bound.cmp(&flow.arity) {
            std::cmp::Ordering::Less => Some(flow),
            std::cmp::Ordering::Equal => self.follow_seeded(source, flow.body, fuel),
            std::cmp::Ordering::Greater => None,
        }
    }

    fn follow_seeded(&self, source: &HirProgram, id: ExprId, fuel: u8) -> Option<CallableFlow> {
        let fuel = fuel.checked_sub(1)?;
        let owner = |body| {
            let descriptor = source.callable_descriptor(body)?;
            if descriptor.open_rows {
                return None;
            }
            Some(CallableFlow {
                body,
                bound: 0,
                arity: u16::try_from(descriptor.formals.len()).ok()?,
            })
        };
        match &source.node(id).kind {
            ExprKind::Closure { body, .. } => owner(*body),
            ExprKind::Reference(Target::Symbol(symbol)) => owner(*self.definitions.get(symbol)?),
            ExprKind::Load(symbol) => self.follow_seeded(source, *self.values.get(symbol)?, fuel),
            ExprKind::Block {
                suspended: false,
                tail: Some(body),
                ..
            } => self.follow_seeded(source, *body, fuel),
            ExprKind::Call(Target::Symbol(symbol), args) => self.apply_seeded_flow(
                source,
                owner(*self.definitions.get(symbol)?)?,
                u16::try_from(args.len()).ok()?,
                fuel,
            ),
            ExprKind::Call(Target::Builtin(CoreOp::Apply), args) => {
                let &[callee, _] = args.as_slice() else {
                    return None;
                };
                let flow = self.follow_seeded(source, callee, fuel)?;
                self.apply_seeded_flow(source, flow, 1, fuel)
            }
            _ => None,
        }
    }
}
