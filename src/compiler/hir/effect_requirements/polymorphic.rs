//! Conservative first-order symbolic proof, separate from runtime authority.
//! Ordinary HIR validates lexical ownership and operation types before this
//! pass. Only explicit action parameters are given symbolic requirements.

use super::contract_rows::AdmittedActionRows;
use super::rows::{EffectRow, EffectScope};
use super::{
    applicative_bundle, applicative_chain, binds_suspension, native_force_requirement,
    strict_host_free_native, CoreOp, EffectRequirements, EffectSummary, ExprId, ExprKind,
    HirProgram, Step, SymbolId, Target,
};
use std::collections::HashMap;

const DEPTH_LIMIT: usize = 96;

#[derive(Clone, Copy)]
enum Event {
    Build,
    Force,
}

pub(super) struct Proof<'a> {
    program: &'a HirProgram,
    closed: &'a [EffectSummary],
    scope: EffectScope,
    formals: HashMap<SymbolId, &'a EffectRow>,
    roots: &'a HashMap<SymbolId, (usize, ExprId)>,
    quantified: &'a HashMap<SymbolId, AdmittedActionRows>,
    fuel: &'a mut usize,
}

impl<'a> Proof<'a> {
    pub(super) fn new(
        program: &'a HirProgram,
        closed: &'a [EffectSummary],
        scope: EffectScope,
        formals: HashMap<SymbolId, &'a EffectRow>,
        roots: &'a HashMap<SymbolId, (usize, ExprId)>,
        quantified: &'a HashMap<SymbolId, AdmittedActionRows>,
        fuel: &'a mut usize,
    ) -> Self {
        Self {
            program,
            closed,
            scope,
            formals,
            roots,
            quantified,
            fuel,
        }
    }

    pub(super) fn bounds(&mut self, body: ExprId) -> (EffectRow, EffectRow) {
        (
            self.event(body, Event::Build, 0),
            self.event(body, Event::Force, 0),
        )
    }

    fn union(&self, a: EffectRow, b: EffectRow) -> EffectRow {
        a.union(&b, self.scope).unwrap_or(EffectRow::UNKNOWN)
    }

    fn callback(&mut self, id: ExprId, arity: usize, event: Event, depth: usize) -> EffectRow {
        match &self.program.node(id).kind {
            ExprKind::Closure { formals, body } if formals.len() == arity => {
                self.event(*body, event, depth + 1)
            }
            ExprKind::Reference(Target::Symbol(name)) => {
                let Some(&(n, body)) = self.roots.get(name) else {
                    return EffectRow::UNKNOWN;
                };
                if n != arity {
                    return EffectRow::UNKNOWN;
                }
                // Do not assume that a callback's own formals share the
                // current owner's quantifiers, or solve recursive bounds.
                self.closed_event(body, event).unwrap_or(EffectRow::UNKNOWN)
            }
            ExprKind::Reference(Target::Builtin(op)) if strict_host_free_native(*op) => {
                EffectRow::EMPTY
            }
            ExprKind::Reference(Target::Builtin(op)) => match native_force_requirement(*op) {
                Some(EffectRequirements::Known(mask)) => match event {
                    Event::Build => EffectRow::EMPTY,
                    Event::Force => EffectRow::from_mask(mask.0),
                },
                _ => EffectRow::UNKNOWN,
            },
            _ => EffectRow::UNKNOWN,
        }
    }

    fn closed_event(&self, id: ExprId, event: Event) -> Option<EffectRow> {
        let value = self.closed[id.0];
        let requirement = match event {
            Event::Build => value.build,
            Event::Force => value.force,
        };
        match requirement {
            EffectRequirements::Known(mask) => Some(EffectRow::from_mask(mask.0)),
            EffectRequirements::Unknown => None,
        }
    }

    fn call(&mut self, at: ExprId, target: SymbolId, args: &[ExprId], depth: usize) -> EffectRow {
        let Some(&(arity, body)) = self.roots.get(&target) else {
            return EffectRow::UNKNOWN;
        };
        if arity != args.len() || body.0 >= at.0 {
            // A forward call or a recursive SCC must never justify its
            // own declaration with the desired result annotation.
            return EffectRow::UNKNOWN;
        }
        let Some(spec) = self.quantified.get(&target) else {
            return EffectRow::UNKNOWN;
        };
        if self.closed[body.0].build != EffectRequirements::NONE {
            return EffectRow::UNKNOWN;
        }
        let mut bindings = Vec::new();
        for (param, &actual) in spec.formals.iter().zip(args) {
            if param.is_none() {
                continue;
            }
            let Ok(variable) = spec.scope.var(bindings.len()) else {
                return EffectRow::UNKNOWN;
            };
            bindings.push((variable, self.event(actual, Event::Force, depth)));
        }
        spec.result
            .substitute(spec.scope, self.scope, &bindings)
            .unwrap_or(EffectRow::UNKNOWN)
    }

    fn both(&mut self, a: ExprId, b: ExprId, mode: Event, depth: usize) -> EffectRow {
        let left = self.event(a, mode, depth);
        let right = self.event(b, mode, depth);
        self.union(left, right)
    }

    fn event(&mut self, id: ExprId, event: Event, depth: usize) -> EffectRow {
        use CoreOp::*;
        use ExprKind::*;
        if *self.fuel == 0 || depth >= DEPTH_LIMIT {
            return EffectRow::UNKNOWN;
        }
        *self.fuel -= 1;
        if let Some(closed) = self.closed_event(id, event) {
            return closed;
        }
        let program = self.program;
        let next = depth + 1;
        match (&program.node(id).kind, event) {
            (Load(id), Event::Force) => self
                .formals
                .get(id)
                .map_or(EffectRow::UNKNOWN, |row| (*row).clone()),
            (Call(Target::Builtin(Execute), args), Event::Build) => match args.as_slice() {
                [plan] => {
                    let build = self.event(*plan, Event::Build, next);
                    let force = self.event(*plan, Event::Force, next);
                    self.union(build, force)
                }
                _ => EffectRow::UNKNOWN,
            },
            (Call(Target::Symbol(target), args), Event::Force) => {
                self.call(id, *target, args, next)
            }
            (Call(Target::Builtin(op), args), Event::Force) => match (op, args.as_slice()) {
                (
                    ActionMap | ActionMapResult | ActionMapOptional | ActResMap | ActOptMap,
                    [f, source],
                ) => {
                    let source = self.event(*source, Event::Force, next);
                    let callback = self.callback(*f, 1, Event::Build, next);
                    self.union(source, callback)
                }
                (op, [f, source]) if binds_suspension(*op) => {
                    let source = self.event(*source, Event::Force, next);
                    let construct = self.callback(*f, 1, Event::Build, next);
                    let callback = self.callback(*f, 1, Event::Force, next);
                    self.union(self.union(source, construct), callback)
                }
                (Apply, [function, actual]) => match program.node(*function).kind {
                    Reference(Target::Symbol(target)) => self.call(id, target, &[*actual], next),
                    _ => EffectRow::UNKNOWN,
                },
                (ApplyTuple, [function, bundle]) => {
                    if let Reference(Target::Symbol(target)) = program.node(*function).kind {
                        return match &program.node(*bundle).kind {
                            Tuple(actuals) => self.call(id, target, actuals, next),
                            _ => EffectRow::UNKNOWN,
                        };
                    }
                    let Some((f, plans)) = applicative_bundle(program, *function, *bundle) else {
                        return EffectRow::UNKNOWN;
                    };
                    let mut total = self.callback(f, plans.len(), Event::Build, next);
                    for &plan in plans {
                        let row = self.event(plan, Event::Force, next);
                        total = self.union(total, row);
                    }
                    total
                }
                (ActionAp, [function, plan]) => {
                    let Some((f, plans)) = applicative_chain(program, *function, *plan) else {
                        return EffectRow::UNKNOWN;
                    };
                    let mut total = self.callback(f, plans.len(), Event::Build, next);
                    for plan in plans {
                        let row = self.event(plan, Event::Force, next);
                        total = self.union(total, row);
                    }
                    total
                }
                (ActionLift2, [f, left, right]) => {
                    let sources = self.both(*left, *right, Event::Force, next);
                    let callback = self.callback(*f, 2, Event::Build, next);
                    self.union(sources, callback)
                }
                (
                    ActResWrap | ActResUnwrap | ActOptWrap | ActOptUnwrap | ActResLift | ActOptLift,
                    [plan],
                ) => self.event(*plan, Event::Force, next),
                (
                    ActionCollect
                    | ActionCollectResult
                    | ActionCollectOptional
                    | ActResCollect
                    | ActOptCollect,
                    [plans],
                ) => {
                    let Sequence(items) = &program.node(*plans).kind else {
                        return EffectRow::UNKNOWN;
                    };
                    let mut total = EffectRow::EMPTY;
                    for &item in items {
                        let row = self.event(item, Event::Force, next);
                        total = self.union(total, row);
                    }
                    total
                }
                _ => EffectRow::UNKNOWN,
            },
            (
                Cases {
                    branches,
                    otherwise,
                },
                mode,
            ) => {
                let mut row = self.event(*otherwise, mode, next);
                for &(guard, branch) in branches {
                    let arm = if matches!(mode, Event::Build) {
                        self.both(guard, branch, Event::Build, next)
                    } else {
                        self.event(branch, Event::Force, next)
                    };
                    row = self.union(row, arm);
                }
                row
            }
            (
                Block {
                    steps,
                    tail,
                    suspended: true,
                },
                Event::Force,
            )
            | (
                Block {
                    steps,
                    tail,
                    suspended: false,
                },
                Event::Build,
            ) => {
                let mut row = EffectRow::EMPTY;
                for step in steps {
                    let id = match step {
                        Step::Define(def) if def.formals.is_empty() => def.body,
                        Step::Evaluate { body, .. } => *body,
                        _ => continue,
                    };
                    let effect = self.event(id, Event::Build, next);
                    row = self.union(row, effect);
                }
                if let Some(id) = tail {
                    let effect = self.event(*id, Event::Build, next);
                    row = self.union(row, effect);
                }
                row
            }
            (
                Block {
                    tail: Some(tail),
                    suspended: false,
                    ..
                },
                Event::Force,
            ) => self.event(*tail, Event::Force, next),
            _ => EffectRow::UNKNOWN,
        }
    }
}
