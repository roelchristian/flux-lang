//! Closed ownership of an indirectly applied value. A matching type alone
//! does not authorize transfer into a body. Derive a bounded source chain from
//! the independently admitted immutable bindings, not an emitter-picked ID.
use super::*;
use std::collections::HashMap;

mod formals;
mod imports;
pub(super) use formals::FormalBindings;
pub(super) use imports::ImportedDonors;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CallableFlow {
    pub(super) body: ExprId,
    pub(super) bound: u16,
    pub(super) arity: u16,
}

#[derive(Clone, Copy, Default)]
struct Flows([Option<CallableFlow>; 2]);

impl Flows {
    fn singleton(value: CallableFlow) -> Self {
        Self([Some(value), None])
    }

    fn insert(&mut self, value: CallableFlow) -> Option<()> {
        if !self.0.contains(&Some(value)) {
            *self.0.iter_mut().find(|slot| slot.is_none())? = Some(value);
        }
        Some(())
    }

    fn extend(&mut self, incoming: Self) -> Option<()> {
        for flow in incoming.0.into_iter().flatten() {
            self.insert(flow)?;
        }
        Some(())
    }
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

    pub(super) fn callable_body(&self, symbol: SymbolId) -> Option<ExprId> {
        self.definitions.get(&symbol).copied()
    }

    /// The checked value initializer, not the body of a declared callable,
    /// bound formal, or pattern. Callers must separately prove lexical access.
    pub(super) fn immutable_value(&self, symbol: SymbolId) -> Option<ExprId> {
        self.values.get(&symbol).copied()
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
            ExprKind::Call(Target::Builtin(CoreOp::ArrowFold | CoreOp::ArrowFoldUntil), _) => {
                crate::hir::NativeKernelSite::admit_host_constructor(
                    ExecutionIr::from_prepared(source),
                    id,
                )
                .is_some()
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
    /// Derive either one exact producer or two alternatives from admitted HIR.
    /// This is not a reification/type lookup or a runtime callback search. Use
    /// one shared fuel counter, so a DAG of aliased branches cannot multiply
    /// exploration. Other native callback contracts keep their narrower flow.
    pub(super) fn application_flows(
        &self,
        source: &HirProgram,
        operand: ExprId,
    ) -> Option<[Option<CallableFlow>; 2]> {
        Some(self.follow_application(source, operand, &mut 32)?.0)
    }

    fn follow_application(&self, source: &HirProgram, id: ExprId, fuel: &mut u8) -> Option<Flows> {
        *fuel = fuel.checked_sub(1)?;
        let owner = |body| closed_flow(source, body).map(Flows::singleton);
        match &source.node(id).kind {
            ExprKind::Closure { body, .. } => owner(*body),
            ExprKind::Reference(Target::Symbol(symbol)) => owner(*self.definitions.get(symbol)?),
            ExprKind::Load(symbol) => {
                self.follow_application(source, *self.values.get(symbol)?, fuel)
            }
            ExprKind::Block {
                suspended: false,
                tail: Some(body),
                ..
            } => self.follow_application(source, *body, fuel),
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                let mut result = Flows::default();
                for arm in branches.iter().map(|(_, arm)| *arm).chain([*otherwise]) {
                    result.extend(self.follow_application(source, arm, fuel)?)?;
                }
                Some(result)
            }
            ExprKind::Call(Target::Symbol(symbol), args) => self.after_application(
                source,
                owner(*self.definitions.get(symbol)?)?,
                u16::try_from(args.len()).ok()?,
                fuel,
            ),
            ExprKind::Call(Target::Builtin(CoreOp::Apply), args) => {
                let &[callee, _] = args.as_slice() else {
                    return None;
                };
                let flows = self.follow_application(source, callee, fuel)?;
                self.after_application(source, flows, 1, fuel)
            }
            _ => None,
        }
    }

    fn after_application(
        &self,
        source: &HirProgram,
        flows: Flows,
        count: u16,
        fuel: &mut u8,
    ) -> Option<Flows> {
        let mut result = Flows::default();
        for mut flow in flows.0.into_iter().flatten() {
            flow.bound = flow.bound.checked_add(count)?;
            match flow.bound.cmp(&flow.arity) {
                std::cmp::Ordering::Less => result.insert(flow)?,
                std::cmp::Ordering::Equal => {
                    result.extend(self.follow_application(source, flow.body, fuel)?)?;
                }
                std::cmp::Ordering::Greater => return None,
            }
        }
        Some(result)
    }

    pub(super) fn tuple_flows(
        &self,
        source: &HirProgram,
        callee: ExprId,
        width: usize,
    ) -> Option<[Option<CallableFlow>; 3]> {
        let mut gas = 32;
        let mut current = self.follow_application(source, callee, &mut gas)?;
        let mut stages = [None; 3];
        let needed = stages.get_mut(..width)?;
        for (index, stage) in needed.iter_mut().enumerate() {
            let [Some(flow), None] = current.0 else {
                return None;
            };
            *stage = Some(flow);
            if index + 1 < width {
                current = self.after_application(source, current, 1, &mut gas)?;
            }
        }
        Some(stages)
    }

    /// Independently derive each first-stage owner and its corresponding
    /// second-stage owner from source. Do not flatten the two branches into
    /// separate whitelists: a residual from a sibling path is not owned by
    /// the producer selected for this fold.
    pub(super) fn seeded_plan(
        &self,
        source: &HirProgram,
        site: super::super::SeededSite,
        admit_choice: bool,
        target: impl Fn(CallableFlow) -> Option<SeededTarget>,
    ) -> Option<SeededPlan> {
        let operand = site.operands[0];
        let path = |[prefix, element]: [CallableFlow; 2]| {
            Some(SeededPath {
                prefix: target(prefix)?,
                element: target(element)?,
            })
        };
        if let Some(flows) = self.seeded_flows(source, operand) {
            return Some(SeededPlan {
                mode: site.mode,
                first: path(flows)?,
                alternate: None,
            });
        }
        if !admit_choice {
            return None;
        }
        let contract = site.contract(ExecutionIr::from_prepared(source))?;
        scalar(contract.accumulator)?;
        scalar(contract.item)?;
        let mut fuel = 32;
        let [Some(first), Some(alternate)] = self.follow_application(source, operand, &mut fuel)?.0
        else {
            return None;
        };
        let mut checked = |prefix| {
            let [Some(element), None] = self
                .after_application(source, Flows::singleton(prefix), 1, &mut fuel)?
                .0
            else {
                return None;
            };
            let stages = path([prefix, element])?;
            (element.bound.checked_add(1)? == element.arity
                && !stages.prefix.shaped
                && !stages.element.shaped)
                .then_some(stages)
        };
        Some(SeededPlan {
            mode: site.mode,
            first: checked(first)?,
            alternate: Some(checked(alternate)?),
        })
    }

    /// Preserve the older single-producer cohort and its shape contracts.
    fn seeded_flows(&self, source: &HirProgram, operand: ExprId) -> Option<[CallableFlow; 2]> {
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
        let owner = |body| closed_flow(source, body);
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

fn closed_flow(source: &HirProgram, body: ExprId) -> Option<CallableFlow> {
    let descriptor = source.callable_descriptor(body)?;
    if descriptor.open_rows {
        return None;
    }
    Some(CallableFlow {
        body,
        bound: 0,
        arity: u16::try_from(descriptor.formals.len()).ok()?,
    })
}
