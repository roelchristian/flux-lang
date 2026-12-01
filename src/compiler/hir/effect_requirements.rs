//! Conservative capability bounds for building values and forcing one action.
//! This private evidence grants no authority. Runtime authorization and
//! operation-specific diagnostics belong to the force-time host boundary.
use super::{CoreOp, ExprId, ExprKind, HirProgram, Step, Target};
use crate::{resolve::SymbolId, Error, HostCapability};
use std::collections::HashMap;

mod contract_rows;
#[cfg(test)]
mod parity;
mod polymorphic;
mod rows;

use contract_rows::{ActionRowSpec, AdmittedActionRows};
use rows::EffectRow;

const ROW_PROOF_FUEL: usize = 65_536;
type Roots = HashMap<SymbolId, (usize, ExprId)>;

/// A set of requirements, deliberately not convertible into host grants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EffectSet(u16);
/// Allowed upper bound on a root declaration's returned action.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EffectContract {
    capabilities: EffectSet,
    kind: EffectContractKind,
    open: Option<ActionRowSpec>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EffectContractKind {
    Plain,
    Fallible,
    Optional,
}

impl EffectContractKind {
    fn admits(self, ty: &crate::types::Type) -> bool {
        match self {
            Self::Plain => matches!(ty, crate::types::Type::Action(_)),
            Self::Fallible => ty.actres_parts().is_some(),
            Self::Optional => ty.actopt_item().is_some(),
        }
    }
}

const LABELS: [(&str, HostCapability); 8] = [
    ("file_read", HostCapability::FileRead),
    ("file_write", HostCapability::FileWrite),
    ("console_input", HostCapability::ConsoleInput),
    ("console_output", HostCapability::ConsoleOutput),
    ("environment", HostCapability::Environment),
    ("arguments", HostCapability::Arguments),
    ("process_id", HostCapability::ProcessId),
    ("clock", HostCapability::Clock),
];

impl EffectContract {
    pub(crate) fn parse(labels: &[String], kind: EffectContractKind) -> Result<Self, String> {
        let mut set = 0;
        for label in labels {
            let capability = LABELS
                .iter()
                .find_map(|(name, capability)| (*name == label).then_some(*capability))
                .ok_or_else(|| format!("unknown host capability `{label}` in action annotation"))?;
            set |= capability as u16;
        }
        Ok(Self {
            capabilities: EffectSet(set),
            kind,
            open: None,
        })
    }

    pub(crate) fn parse_open(
        result: &crate::parser::ActionEffectRow,
        kind: EffectContractKind,
        input_rows: &[Option<String>],
    ) -> Result<Self, String> {
        let mut contract = Self::parse(&result.capabilities, kind)?;
        contract.open = Some(ActionRowSpec::new(
            contract.capabilities,
            input_rows,
            &result.variables,
            kind,
        )?);
        Ok(contract)
    }

    pub(super) fn row_spec(&self) -> Option<&ActionRowSpec> {
        self.open.as_ref()
    }

    pub(crate) fn has_row_parameters(&self) -> bool {
        self.row_spec().is_some()
    }

    pub(crate) fn parameter_rows(&self) -> Vec<(usize, String)> {
        self.row_spec()
            .into_iter()
            .flat_map(ActionRowSpec::parameter_rows)
            .collect()
    }

    pub(crate) fn labels(&self) -> Vec<String> {
        LABELS
            .iter()
            .filter(|(_, capability)| self.capabilities.0 & (*capability as u16) != 0)
            .map(|(name, _)| (*name).to_owned())
            .chain(
                self.row_spec()
                    .into_iter()
                    .flat_map(ActionRowSpec::result_labels),
            )
            .collect()
    }

    fn allows(&self, actual: EffectRequirements) -> bool {
        matches!(actual, EffectRequirements::Known(actual) if actual.0 & !self.capabilities.0 == 0)
    }
}

pub(super) fn validate_contracts(program: &HirProgram) -> Result<(), Error> {
    if program.effect_contracts.is_empty() {
        return Ok(());
    }
    let nodes = derive_nodes(program);
    let invalid = |span: super::Span, message: &str| {
        crate::diagnostic::Diagnostic::new(crate::diagnostic::Category::InvalidHir, span, message)
            .into_error()
    };
    let roots = root_definitions(program);
    let quantified = quantified_definitions(program);
    let mut row_fuel = ROW_PROOF_FUEL;
    let mut checked = 0;
    for def in program.groups.iter().flatten() {
        let Some(contract) = program.effect_contracts.get(&def.symbol) else {
            continue;
        };
        checked += 1;
        let node = program.node(def.body);
        let actual = nodes[def.body.0];
        let mut declared = Some(&def.scheme.ty);
        for _ in &def.formals {
            declared = match declared {
                Some(crate::types::Type::Fun(_, next)) => Some(next.as_ref()),
                _ => None,
            };
        }
        if !contract.kind.admits(&node.ty) || !declared.is_some_and(|ty| contract.kind.admits(ty)) {
            return Err(invalid(
                node.span,
                "closed effect contract disagrees with its checked action kind",
            ));
        }
        if let Some(spec) = contract.row_spec() {
            if !spec.agrees(contract.capabilities, contract.kind) {
                return Err(invalid(
                    node.span,
                    "inconsistent quantified action effect declaration",
                ));
            }
            let admitted = spec
                .admit(def.symbol, def.formals.len(), &def.scheme.ty)
                .map_err(|error| invalid(node.span, &error))?;
            let formals = def
                .formals
                .iter()
                .copied()
                .zip(&admitted.formals)
                .filter_map(|(id, row)| Some((id, row.as_ref()?)))
                .collect();
            let mut proof = polymorphic::Proof::new(
                program,
                &nodes,
                admitted.scope,
                formals,
                &roots,
                &quantified,
                &mut row_fuel,
            );
            let (build, force) = proof.bounds(def.body);
            if build != EffectRow::EMPTY {
                return Err(invalid(
                    node.span,
                    "cannot establish effect-free construction for annotated action",
                ));
            }
            if force.is_bounded_by(&admitted.result, admitted.scope) != Ok(true) {
                let why = if force == EffectRow::UNKNOWN {
                    "cannot prove the quantified effect requirements of this action"
                } else {
                    "action requires a host capability or row variable not listed in its effect annotation"
                };
                return Err(invalid(node.span, why));
            }
            continue;
        }
        if actual.build != EffectRequirements::NONE {
            return Err(invalid(
                node.span,
                "cannot establish effect-free construction for annotated action",
            ));
        }
        if !contract.allows(actual.force) {
            let message = if actual.force == EffectRequirements::Unknown {
                "cannot prove the closed effect requirements of this action"
            } else {
                "action requires a host capability not listed in its closed effect annotation"
            };
            return Err(invalid(node.span, message));
        }
    }
    if checked != program.effect_contracts.len() {
        return Err(invalid(
            super::Span::default(),
            "closed effect contract lacks a root declaration",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EffectRequirements {
    Known(EffectSet),
    Unknown,
}

impl EffectRequirements {
    const NONE: Self = Self::Known(EffectSet(0));

    fn one(capability: HostCapability) -> Self {
        Self::Known(EffectSet(capability as u16))
    }

    fn union(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::Known(left), Self::Known(right)) => Self::Known(EffectSet(left.0 | right.0)),
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EffectSummary {
    /// Eager host interactions needed to produce the value.
    pub(crate) build: EffectRequirements,
    /// Additional host interactions when forcing the produced value once.
    pub(crate) force: EffectRequirements,
}

impl EffectSummary {
    const PURE_VALUE: Self = Self {
        build: EffectRequirements::NONE,
        force: EffectRequirements::NONE,
    };
    const UNKNOWN: Self = Self {
        build: EffectRequirements::Unknown,
        force: EffectRequirements::Unknown,
    };

    fn branch(self, right: Self) -> Self {
        Self {
            build: self.build.union(right.build),
            force: self.force.union(right.force),
        }
    }

    fn after(self, prerequisite: EffectRequirements) -> Self {
        Self {
            build: prerequisite.union(self.build),
            ..self
        }
    }
}

/// Private checked observation. In particular, no cached result is attached
/// to a raw HirProgram: callers can edit its public arena. Every observation
/// validates the exact tree and recomputes from lexical, post-order HIR.
#[cfg(test)]
pub(crate) fn checked_entry_effects(program: &HirProgram) -> Result<EffectSummary, Error> {
    super::validate(program)?;
    let nodes = derive_nodes(program);
    let eager = program
        .groups
        .iter()
        .flatten()
        .filter(|def| def.formals.is_empty())
        .map(|def| nodes[def.body.0].build)
        .fold(EffectRequirements::NONE, EffectRequirements::union);
    Ok(program
        .entry
        .map_or(EffectSummary::PURE_VALUE, |id| nodes[id.0])
        .after(eager))
}

/// Only called by inspection of an independently admitted program.
pub(super) fn proved_force_labels(program: &HirProgram, id: ExprId) -> Option<Vec<String>> {
    let ty = &program.node(id).ty;
    if ![
        EffectContractKind::Plain,
        EffectContractKind::Optional,
        EffectContractKind::Fallible,
    ]
    .into_iter()
    .any(|kind| kind.admits(ty))
    {
        return None;
    }
    let EffectRequirements::Known(mask) = derive_nodes(program)[id.0].force else {
        return None;
    };
    Some(
        LABELS
            .iter()
            .filter(|(_, capability)| mask.0 & (*capability as u16) != 0)
            .map(|(label, _)| (*label).to_owned())
            .collect(),
    )
}

fn root_definitions(program: &HirProgram) -> Roots {
    program
        .groups
        .iter()
        .flatten()
        .map(|def| (def.symbol, (def.formals.len(), def.body)))
        .collect()
}

fn quantified_definitions(program: &HirProgram) -> HashMap<SymbolId, AdmittedActionRows> {
    program
        .groups
        .iter()
        .flatten()
        .filter_map(|def| {
            let contract = program.effect_contracts.get(&def.symbol)?;
            let row = contract.row_spec()?;
            row.agrees(contract.capabilities, contract.kind)
                .then_some(())?;
            let spec = row
                .admit(def.symbol, def.formals.len(), &def.scheme.ty)
                .ok()?;
            Some((def.symbol, spec))
        })
        .collect()
}

fn derive_nodes(program: &HirProgram) -> Vec<EffectSummary> {
    let roots = root_definitions(program);
    let quantified = quantified_definitions(program);
    let mut nodes = Vec::with_capacity(program.arena.len());
    for node in &program.arena {
        nodes.push(derive(&node.kind, program, &nodes, &roots, &quantified));
    }
    nodes
}

fn derive(
    kind: &ExprKind,
    program: &HirProgram,
    nodes: &[EffectSummary],
    roots: &Roots,
    quantified: &HashMap<SymbolId, AdmittedActionRows>,
) -> EffectSummary {
    use EffectRequirements::Unknown;
    const NONE: EffectRequirements = EffectRequirements::NONE;
    use ExprKind::*;
    let at = |id: ExprId| nodes[id.0];
    let eager_iter = |children: &[ExprId]| {
        children
            .iter()
            .map(|&id| at(id).build)
            .fold(NONE, EffectRequirements::union)
    };
    let root = |id: SymbolId, arity| {
        let &(count, body) = roots.get(&id)?;
        if count == arity {
            nodes.get(body.0).copied()
        } else {
            None
        }
    };
    let checked_call = |id: SymbolId, args: &[ExprId]| {
        let Some(mut summary) = root(id, args.len()) else {
            return EffectSummary::UNKNOWN;
        };
        // An earlier concrete body must already have a construction
        // proof. Forward and recursive uses do not prove themselves.
        if let Some(spec) = quantified.get(&id).filter(|_| summary.build == NONE) {
            let substitutions = spec
                .formals
                .iter()
                .zip(args)
                .filter_map(|(param, arg)| {
                    param.as_ref()?;
                    Some(match at(*arg).force {
                        EffectRequirements::Known(mask) => EffectRow::from_mask(mask.0),
                        Unknown => EffectRow::UNKNOWN,
                    })
                })
                .enumerate()
                .map(|(i, value)| Some((spec.scope.var(i).ok()?, value)))
                .collect::<Option<Vec<_>>>();
            summary.force = substitutions
                .and_then(|entries| {
                    spec.result
                        .substitute(spec.scope, spec.scope, &entries)
                        .ok()
                })
                .and_then(|row| row.closed_mask())
                .map_or(Unknown, |mask| EffectRequirements::Known(EffectSet(mask)));
        }
        summary
    };
    let invoke = |id: ExprId, count| match &program.node(id).kind {
        Closure { formals, body } if formals.len() == count => at(*body),
        Reference(Target::Symbol(id)) => root(*id, count).unwrap_or(EffectSummary::UNKNOWN),
        Reference(Target::Builtin(op)) if strict_host_free_native(*op) => EffectSummary::PURE_VALUE,
        Reference(Target::Builtin(op)) => native_force_requirement(*op)
            .map(|force| EffectSummary { build: NONE, force })
            .unwrap_or(EffectSummary::UNKNOWN),
        _ => EffectSummary::UNKNOWN,
    };
    // A monadic pipeline immediately applies a hygienic closure whose
    // body binds the preceding plan. Specialize only this exact checked
    // shape at the application site; a shared closure's general summary
    // must not acquire requirements from one particular call.
    let applied_bind = |f: ExprId, argument: ExprId| {
        let Closure { formals, body } = &program.node(f).kind else {
            return None;
        };
        let [formal] = formals.as_slice() else {
            return None;
        };
        let Call(Target::Builtin(op), parameters) = &program.node(*body).kind else {
            return None;
        };
        let [callback, plan] = parameters.as_slice() else {
            return None;
        };
        if !binds_suspension(*op) || !matches!(program.node(*plan).kind, Load(id) if id == *formal)
        {
            return None;
        }
        let call = invoke(*callback, 1);
        Some(EffectSummary {
            build: at(*callback).build,
            force: at(argument).force.union(call.build).union(call.force),
        })
    };
    let pure = EffectSummary::PURE_VALUE;
    match kind {
        Literal(_) | Reference(_) | Closure { .. } => pure,
        Load(id) => EffectSummary {
            build: NONE,
            force: root(*id, 0).map_or(Unknown, |value| value.force),
        },
        Call(target, args) => {
            let arguments = eager_iter(args);
            let op = match target {
                Target::Builtin(op) => op,
                Target::Constructor(_) => return pure.after(arguments),
                Target::Symbol(id) => return checked_call(*id, args).after(arguments),
                Target::Projection(_) => {
                    return EffectSummary {
                        build: arguments,
                        force: Unknown,
                    }
                }
                _ => return EffectSummary::UNKNOWN,
            };
            if let Some(requirement) = native_force_requirement(*op) {
                return EffectSummary {
                    build: arguments,
                    force: requirement,
                };
            }
            match (op, args.as_slice()) {
                (CoreOp::Execute, [plan]) => EffectSummary {
                    build: arguments.union(at(*plan).force),
                    // The value produced by a force is not itself forced.
                    // Its latent requirements remain unknown on a later force.
                    force: Unknown,
                },
                (
                    CoreOp::ActionMap
                    | CoreOp::ActionMapResult
                    | CoreOp::ActionMapOptional
                    | CoreOp::ActResMap
                    | CoreOp::ActOptMap,
                    [f, plan],
                ) => EffectSummary {
                    build: arguments,
                    // A mapped callback can return a new action as data.
                    force: at(*plan).force.union(invoke(*f, 1).build),
                },
                (op, [f, plan]) if binds_suspension(*op) => {
                    let callback = invoke(*f, 1);
                    EffectSummary {
                        build: arguments,
                        force: at(*plan).force.union(callback.build).union(callback.force),
                    }
                }
                (
                    CoreOp::ActionTraverse
                    | CoreOp::ActionTraverseResult
                    | CoreOp::ActionTraverseOptional
                    | CoreOp::ActResTraverse
                    | CoreOp::ActOptTraverse,
                    [f, _],
                ) => {
                    let callback = invoke(*f, 1);
                    EffectSummary {
                        build: arguments,
                        force: callback.build.union(callback.force),
                    }
                }
                (
                    CoreOp::ActionCollect
                    | CoreOp::ActionCollectResult
                    | CoreOp::ActionCollectOptional
                    | CoreOp::ActResCollect
                    | CoreOp::ActOptCollect,
                    [plans],
                ) => EffectSummary {
                    build: arguments,
                    force: match &program.node(*plans).kind {
                        Sequence(items) => items
                            .iter()
                            .fold(NONE, |all, &item| all.union(at(item).force)),
                        _ => Unknown,
                    },
                },
                (
                    CoreOp::ActResWrap
                    | CoreOp::ActResUnwrap
                    | CoreOp::ActOptWrap
                    | CoreOp::ActOptUnwrap
                    | CoreOp::ActResLift
                    | CoreOp::ActOptLift,
                    [plan],
                ) => EffectSummary {
                    build: arguments,
                    force: at(*plan).force,
                },
                (CoreOp::ActResFromInner | CoreOp::ActOptFromInner, [_]) => pure.after(arguments),
                (CoreOp::ActionLift2, [f, left, right]) => EffectSummary {
                    build: arguments,
                    force: at(*left)
                        .force
                        .union(at(*right).force)
                        .union(invoke(*f, 2).build),
                },
                (CoreOp::ActionAp, [function, plan])
                    if matches!(
                        program.node(*function).kind,
                        Call(Target::Builtin(CoreOp::ActionMap | CoreOp::ActionAp), _)
                    ) =>
                {
                    let force = applicative_chain(program, *function, *plan).map_or(
                        Unknown,
                        |(callback, plans)| {
                            plans
                                .iter()
                                .fold(invoke(callback, plans.len()).build, |set, id| {
                                    set.union(at(*id).force)
                                })
                        },
                    );
                    EffectSummary {
                        build: arguments,
                        force,
                    }
                }
                (
                    CoreOp::ActionAp | CoreOp::ActResApply | CoreOp::ActOptApply,
                    [function, plan],
                ) => EffectSummary {
                    build: arguments,
                    force: match &program.node(*function).kind {
                        Call(
                            Target::Builtin(
                                CoreOp::ActionPure | CoreOp::ActResPure | CoreOp::ActOptPure,
                            ),
                            payload,
                        ) => match payload.as_slice() {
                            [f] => at(*function)
                                .force
                                .union(at(*plan).force)
                                .union(invoke(*f, 1).build),
                            _ => Unknown,
                        },
                        _ => Unknown,
                    },
                },
                (CoreOp::Apply, [f, argument]) => {
                    let applied = match program.node(*f).kind {
                        Reference(Target::Symbol(id)) => checked_call(id, &[*argument]),
                        _ => applied_bind(*f, *argument).unwrap_or_else(|| invoke(*f, 1)),
                    };
                    applied.after(arguments)
                }
                (CoreOp::ApplyTuple, [f, tuple])
                    if matches!(program.node(*f).kind, Closure { .. }) =>
                {
                    if let Some((f, plans)) = applicative_bundle(program, *f, *tuple) {
                        let force = plans
                            .iter()
                            .fold(invoke(f, plans.len()).build, |set, plan| {
                                set.union(at(*plan).force)
                            });
                        EffectSummary {
                            build: arguments,
                            force,
                        }
                    } else if let Tuple(items) = &program.node(*tuple).kind {
                        invoke(*f, items.len()).after(arguments)
                    } else {
                        EffectSummary::UNKNOWN
                    }
                }
                (CoreOp::ApplyTuple, [f, tuple]) => match &program.node(*tuple).kind {
                    Tuple(items) => match program.node(*f).kind {
                        Reference(Target::Symbol(id)) => checked_call(id, items).after(arguments),
                        _ => invoke(*f, items.len()).after(arguments),
                    },
                    _ => EffectSummary::UNKNOWN,
                },
                (op, _) if strict_host_free_native(*op) => pure.after(arguments),
                _ => EffectSummary::UNKNOWN,
            }
        }
        Tuple(children) | Sequence(children) => pure.after(eager_iter(children)),
        Record(fields) => pure.after(
            fields
                .iter()
                .map(|(_, id)| at(*id).build)
                .fold(NONE, EffectRequirements::union),
        ),
        Dictionary(entries) => pure.after(
            entries
                .iter()
                .flat_map(|&(key, value)| [key, value])
                .map(|id| at(id).build)
                .fold(NONE, EffectRequirements::union),
        ),
        Cases {
            branches,
            otherwise,
        } => branches
            .iter()
            .fold(at(*otherwise), |result, &(test, body)| {
                result.branch(at(body)).after(at(test).build)
            }),
        Match { value, arms } => arms
            .iter()
            .map(|arm| at(arm.body))
            .reduce(EffectSummary::branch)
            .unwrap_or(pure)
            .after(at(*value).build),
        Recover { result, arms } => arms.iter().map(|arm| at(arm.body)).fold(
            EffectSummary {
                build: at(*result).build,
                force: Unknown,
            },
            EffectSummary::branch,
        ),
        Block { steps, tail, .. } | Fallible { steps, tail, .. } => {
            let eager = steps
                .iter()
                .filter_map(|step| match step {
                    Step::Define(def) if def.formals.is_empty() => Some(def.body),
                    Step::Evaluate { body, .. } => Some(*body),
                    _ => None,
                })
                .map(|id| at(id).build)
                .fold(NONE, EffectRequirements::union);
            let body = tail.map_or(pure, at).after(eager);
            match kind {
                Block {
                    suspended: true, ..
                } => EffectSummary {
                    build: NONE,
                    force: body.build,
                },
                Block {
                    suspended: false, ..
                } => body,
                _ => pure.after(body.build),
            }
        }
        Raise { payload, .. } => pure.after(at(*payload).build),
        Propagate { result, .. } => EffectSummary {
            build: at(*result).build,
            force: Unknown,
        },
        Pipeline(stages) => {
            let mut stages = stages.iter();
            let Some(last) = stages.next_back() else {
                return pure;
            };
            at(last.expr).after(
                stages
                    .map(|stage| at(stage.expr).build)
                    .fold(NONE, EffectRequirements::union),
            )
        }
    }
}

// These strict kernels neither call user code nor enter the host.
// Optional and Result constructors keep a suspended value suspended.
// Symbolic @::N elaborates to a map followed by ordered applicative
// stages. Only accept an exact native Action chain and a bounded arity;
// a nested action that happens to return a function is still opaque.
fn applicative_chain(
    program: &HirProgram,
    function: ExprId,
    source: ExprId,
) -> Option<(ExprId, Vec<ExprId>)> {
    let mut plans = vec![source];
    let mut next = function;
    for _ in 0..64 {
        let ExprKind::Call(Target::Builtin(op), args) = &program.node(next).kind else {
            return None;
        };
        let [left, right] = args.as_slice() else {
            return None;
        };
        plans.push(*right);
        match op {
            CoreOp::ActionMap => {
                plans.reverse();
                return Some((*left, plans));
            }
            CoreOp::ActionAp => next = *left,
            _ => return None,
        }
    }
    None
}

// Canonical lifting evaluates all operands through a tuple-bound closure.
// Match its admitted lexical identities, not generated source names.
fn applicative_bundle(
    program: &HirProgram,
    f: ExprId,
    bundle: ExprId,
) -> Option<(ExprId, &[ExprId])> {
    let ExprKind::Closure { formals, body } = &program.node(f).kind else {
        return None;
    };
    let ExprKind::Tuple(arguments) = &program.node(bundle).kind else {
        return None;
    };
    let [callback, plans @ ..] = arguments.as_slice() else {
        return None;
    };
    if formals.len() != arguments.len() || plans.len() < 2 {
        return None;
    }
    let ExprKind::Call(Target::Builtin(CoreOp::ActionAp), args) = &program.node(*body).kind else {
        return None;
    };
    let [function, source] = args.as_slice() else {
        return None;
    };
    let (callee, parameter_plans) = applicative_chain(program, *function, *source)?;
    if parameter_plans.len() + 1 != formals.len() {
        return None;
    }
    let exact = std::iter::once(callee).chain(parameter_plans);
    exact.zip(formals).all(|(expression, symbol)| {
        matches!(program.node(expression).kind, ExprKind::Load(id) if id == *symbol)
    }).then_some((*callback, plans))
}

fn binds_suspension(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        ActionBind
            | ActionBindResult
            | ActionBindOptional
            | ActResBind
            | ActOptBind
            | ActResRecover
            | ActOptRecover
    )
}

fn strict_host_free_native(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        Add | Sub
            | Mul
            | Div
            | Negate
            | Abs
            | Equal
            | NotEqual
            | Lt
            | Le
            | Gt
            | Ge
            | Present
            | Absent
            | ResultSuccess
            | ResultFailure
            | ResOk
    )
}

fn native_force_requirement(op: CoreOp) -> Option<EffectRequirements> {
    if matches!(
        op,
        CoreOp::ActionPure | CoreOp::ActResPure | CoreOp::ActOptPure
    ) {
        return Some(EffectRequirements::NONE);
    }
    let effect = op.native_host_effect()?;
    effect
        .complete
        .then(|| EffectRequirements::one(effect.guard))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        parser,
        semantic::{self, Mode, Policy},
    };

    fn checked(source: &str) -> HirProgram {
        let prefixed = format!("<< \"io\"\n{source}");
        let parsed = parser::parse_with_syntax(&prefixed, parser::SyntaxPolicy::Canonical).unwrap();
        semantic::prepare(&parsed, Mode::Script, Policy::TypedOnly)
            .unwrap()
            .hir()
            .unwrap()
            .clone()
    }

    #[test]
    fn combines_observed_capabilities_but_not_construction() {
        let p = checked(
            r#"
pending := io.write "not-executed" "text"
! =>
    a := ! (io.read "read-on-force")
    b := ! print "print-on-force"
    ()
"#,
        );
        let summary = checked_entry_effects(&p).unwrap();
        assert_eq!(summary.build, EffectRequirements::NONE);
        assert_eq!(
            summary.force,
            EffectRequirements::one(HostCapability::FileRead)
                .union(EffectRequirements::one(HostCapability::ConsoleOutput)),
        );
    }

    #[test]
    fn nested_action_return_does_not_execute_and_second_force_is_unknown() {
        for (body, expected) in [
            (
                "! (act.pure (io.read \"never-forced\"))",
                EffectRequirements::NONE,
            ),
            (
                "! (! (act.pure (io.read \"later\")))",
                EffectRequirements::Unknown,
            ),
        ] {
            let p = checked(&format!(
                "<< \"act\"\n! =>\n    ignored := {body}\n    ()\n"
            ));
            assert_eq!(checked_entry_effects(&p).unwrap().force, expected);
        }
    }

    #[test]
    fn lexical_root_calls_and_values_propagate_force_requirements() {
        for source in [
            "plan := io.read \"dynamic\"\n! =>\n    ignored := ! plan\n    ()\n",
            "plan(x:s) := io.read x\n! =>\n    ignored := ! (plan \"dynamic\")\n    ()\n",
        ] {
            let p = checked(source);
            assert_eq!(
                checked_entry_effects(&p).unwrap().force,
                EffectRequirements::one(HostCapability::FileRead)
            );
        }
    }

    #[test]
    fn independent_admission_rejects_a_forged_closed_requirement() {
        let mut p = checked(
            "plan : !{console_output} (()^ioerr) := print \"opaque\"
! =>
    ! plan
",
        );
        assert_eq!(p.effect_contracts.len(), 1);
        *p.effect_contracts.values_mut().next().unwrap() =
            EffectContract::parse(&[], EffectContractKind::Plain).unwrap();
        let rejected = super::super::validate(&p).unwrap_err();
        assert!(rejected.message.contains("not listed"), "{rejected}");
        let mut output = Vec::new();
        assert!(crate::hir_eval::run_with_output(&p, &mut output).is_err());
        assert!(output.is_empty());
    }

    #[test]
    fn force_bounds_distinguish_known_map_bind_traverse_and_collection() {
        use HostCapability::{ConsoleOutput, FileRead};
        let console = EffectRequirements::one(ConsoleOutput);
        let file = EffectRequirements::one(FileRead);
        for (source, expected) in [
            ("@: &echo (act.pure 42z)", EffectRequirements::NONE),
            ("@>> &echo (act.pure 42z)", console),
            (
                "@:: (act.pure &echo) (act.pure 42z)",
                EffectRequirements::NONE,
            ),
            ("@>/ &echo [42z 13z]", console),
            ("@// [io.read \"first\" io.read \"second\"]", file),
        ] {
            let p = checked(&format!(
                "<< \"act\"\necho(x:z) : !(()^ioerr) := print x\n! =>\n    ignored := ! ({source})\n    ()\n"
            ));
            let summary = checked_entry_effects(&p).unwrap();
            assert_eq!(summary.build, EffectRequirements::NONE, "{source}");
            assert_eq!(summary.force, expected, "{source}");
        }
    }

    #[test]
    fn unknown_callable_action_parameter_cannot_claim_a_finite_bound() {
        let p = checked(
            "<< \"act\"\nplan(f:z -> !(()^ioerr)) : !(()^ioerr) := @>> f (act.pure 42z)\necho(x:z) : !(()^ioerr) := print x\n! =>\n    ! (plan &echo)\n",
        );
        assert_eq!(
            checked_entry_effects(&p).unwrap().force,
            EffectRequirements::Unknown
        );
    }

    #[test]
    fn independent_admission_rejects_a_forged_composed_action_kind() {
        let mut p = checked(
            "plan : !{console_output}<()^ioerr> := !< (print \"opaque\")
! =>
    ! plan
",
        );
        let contract = p.effect_contracts.values_mut().next().unwrap();
        contract.kind = EffectContractKind::Optional;
        let rejected = super::super::validate(&p).unwrap_err();
        assert!(
            rejected.message.contains("checked action kind"),
            "{rejected}"
        );
        let mut output = Vec::new();
        assert!(crate::hir_eval::run_with_output(&p, &mut output).is_err());
        assert!(output.is_empty());
    }

    #[test]
    fn forged_quantified_bound_cannot_omit_forwarded_force_requirements() {
        use crate::parser::ActionEffectRow;
        let mut program = checked("pass(plan: !{~e} z): !{~e} z := plan\n");
        *program.effect_contracts.values_mut().next().unwrap() = EffectContract::parse_open(
            &ActionEffectRow {
                capabilities: vec![],
                variables: vec![],
            },
            EffectContractKind::Plain,
            &[Some("e".to_owned())],
        )
        .unwrap();
        let error = super::super::validate(&program).unwrap_err();
        assert!(error.message.contains("row variable not listed"), "{error}");
    }

    #[test]
    fn edited_arena_cannot_reuse_checked_evidence() {
        let mut p = checked("! =>\n    ! print \"opaque\"\n");
        assert_eq!(
            checked_entry_effects(&p).unwrap().force,
            EffectRequirements::one(HostCapability::ConsoleOutput)
        );
        let node = p
            .arena
            .iter_mut()
            .find(|node| {
                matches!(
                    node.kind,
                    ExprKind::Call(Target::Builtin(CoreOp::IoPrint), _)
                )
            })
            .unwrap();
        let ExprKind::Call(_, args) = &mut node.kind else {
            unreachable!()
        };
        args.push(ExprId(usize::MAX));
        assert!(checked_entry_effects(&p).is_err());
    }
}
