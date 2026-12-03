//! Admission-time selection of concrete, checked lane operations.
use super::super::finite_real_literal;
use crate::{
    builtins::{for_operation, CallbackBehavior, Effect},
    core::operation::Operation,
    hir::{CoreOp, ExprId, ExprKind, HirProgram, LiftMode, Literal, Target},
    hir_eval::{
        numeric::{
            callback::ScalarUnary,
            real_lane::{CheckedBinary, CheckedUnary},
            TotalRealUnary,
        },
        Function, V,
    },
    resolve::SymbolId,
    types::{Prim, Type},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Domain {
    Real,
    Bool,
    Integer,
    Natural,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lane {
    Real(u64),
    Bool(bool),
}

impl Lane {
    pub(super) fn real(r: f64) -> Option<Self> {
        r.is_finite().then_some(Self::Real(r.to_bits()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unary {
    Real(TotalRealUnary),
    CheckedReal(CheckedUnary),
    ToReal,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Binary {
    Real(RealBinary),
    CheckedReal(CheckedBinary),
    Compare(CoreOp),
    Bool(BoolBinary),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RealBinary {
    Add,
    Sub,
    Mul,
    Div,
}

impl RealBinary {
    pub(super) fn checked(op: CoreOp) -> Option<Self> {
        Some(match op {
            CoreOp::Add => Self::Add,
            CoreOp::Sub => Self::Sub,
            CoreOp::Mul => Self::Mul,
            CoreOp::Div => Self::Div,
            _ => return None,
        })
    }

    #[inline]
    pub(super) fn apply(self, left: f64, right: f64) -> f64 {
        match self {
            Self::Add => left + right,
            Self::Sub => left - right,
            Self::Mul => left * right,
            Self::Div => left / right,
        }
    }

    pub(super) fn total_with_right(self, right: f64) -> bool {
        right.is_finite()
            && match self {
                Self::Add | Self::Sub => right == 0.0,
                Self::Mul => right.abs() <= 1.0,
                Self::Div => right.abs() >= 1.0,
            }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BoolBinary {
    And,
    Or,
    Equal,
    NotEqual,
}

impl BoolBinary {
    pub(super) fn checked(op: CoreOp) -> Option<Self> {
        Some(match op {
            CoreOp::And => Self::And,
            CoreOp::Or => Self::Or,
            CoreOp::Equal => Self::Equal,
            CoreOp::NotEqual => Self::NotEqual,
            _ => return None,
        })
    }

    #[inline]
    pub(super) fn apply(self, left: bool, right: bool) -> bool {
        match self {
            Self::And => left & right,
            Self::Or => left | right,
            Self::Equal => left == right,
            Self::NotEqual => left != right,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reduction {
    Sum,
    All,
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mapper {
    Core(CoreOp),
    Load(SymbolId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Callback {
    target: Mapper,
    id: ExprId,
}

impl Callback {
    fn source(p: &HirProgram, id: ExprId, item: &Type) -> Option<Self> {
        let node = p.arena.get(id.0)?;
        if node.table_schema.is_some()
            || node.callee_type.is_some()
            || node.lift_mode.is_some()
            || node.evidence.is_some()
            || !Self::signature(&node.ty, item)
        {
            return None;
        }
        let target = match node.kind {
            ExprKind::Reference(Target::Builtin(op)) => Mapper::Core(op),
            ExprKind::Load(symbol) | ExprKind::Reference(Target::Symbol(symbol)) => {
                Mapper::Load(symbol)
            }
            _ => return None,
        };
        Some(Self { id, target })
    }

    fn signature(ty: &Type, item: &Type) -> bool {
        matches!(ty, Type::Fun(input, output) if input.as_ref() == item && output.as_ref() == item)
    }

    pub(super) fn kernel<'a>(
        self,
        domain: Domain,
        lookup: impl Fn(SymbolId) -> Option<&'a V>,
    ) -> Option<Unary> {
        let item = Type::Prim(match domain {
            Domain::Real => Prim::R,
            Domain::Bool => Prim::B,
            _ => return None,
        });
        let op = match self.target {
            Mapper::Core(op) => op,
            Mapper::Load(symbol) => {
                let V::Fun(f) = lookup(symbol)? else {
                    return None;
                };
                let Function::Core(op, declared, None) = &f.code else {
                    return None;
                };
                if f.bound.is_some() || !Self::signature(declared, &item) {
                    return None;
                }
                *op
            }
        };
        Some(match ScalarUnary::checked(op, &item)? {
            ScalarUnary::Real(op) => Unary::Real(op),
            ScalarUnary::Not => Unary::Not,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source<L = Lane> {
    Load(SymbolId),
    Literal(L),
    Unary(Unary, ExprId),
    Binary(Binary, ExprId, ExprId),
    Reduce(Reduction, ExprId),
    Map(Callback, ExprId),
}

impl<L> Source<L> {
    pub(super) fn checked_real(&self) -> bool {
        matches!(
            self,
            Self::Unary(Unary::CheckedReal(_), _) | Self::Binary(Binary::CheckedReal(_), _, _)
        )
    }

    pub(super) fn operands(self) -> [Option<ExprId>; 2] {
        match self {
            Self::Unary(_, x) | Self::Reduce(_, x) | Self::Map(_, x) => [Some(x), None],
            Self::Binary(_, a, b) => [Some(a), Some(b)],
            Self::Load(_) | Self::Literal(_) => [None, None],
        }
    }
}

pub(super) fn type_shape(ty: &Type) -> Option<(Domain, bool)> {
    let element = ty.array_element();
    let domain = match element.unwrap_or(ty) {
        Type::Prim(Prim::R) => Domain::Real,
        Type::Prim(Prim::B) => Domain::Bool,
        Type::Prim(Prim::Z) => Domain::Integer,
        Type::Prim(Prim::N) => Domain::Natural,
        _ => return None,
    };
    Some((domain, element.is_some()))
}

pub(super) fn can_start(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        Map | ArrayMap
            | ToReal
            | Not
            | And
            | Or
            | Add
            | Sub
            | Mul
            | Div
            | Equal
            | NotEqual
            | Lt
            | Le
            | Gt
            | Ge
            | Sum
            | All
            | Any
    ) || TotalRealUnary::from_core(op).is_some()
        || CheckedUnary::from_core(op).is_some()
        || CheckedBinary::from_core(op).is_some()
}

pub(super) fn literal(literal: &Literal, domain: Domain) -> Option<Lane> {
    match (literal, domain) {
        (_, Domain::Real) => Some(Lane::Real(finite_real_literal(literal)?.to_bits())),
        (Literal::Bool(v), Domain::Bool) => Some(Lane::Bool(*v)),
        _ => None,
    }
}

/// Domain checking common to ready instructions and single-input regions.
pub(super) fn unary(op: CoreOp, output: Domain, input: Domain) -> Option<Unary> {
    match (op, output, input) {
        (CoreOp::Not, Domain::Bool, Domain::Bool) => Some(Unary::Not),
        (CoreOp::ToReal, Domain::Real, Domain::Real | Domain::Integer | Domain::Natural) => {
            Some(Unary::ToReal)
        }
        (op, Domain::Real, Domain::Real) => TotalRealUnary::from_core(op)
            .map(Unary::Real)
            .or_else(|| CheckedUnary::from_core(op).map(Unary::CheckedReal)),
        _ => None,
    }
}

pub(super) fn binary(op: CoreOp, output: Domain, left: Domain, right: Domain) -> Option<Binary> {
    use CoreOp::*;
    match (op, output, left, right) {
        (op, Domain::Bool, Domain::Bool, Domain::Bool) => {
            Some(Binary::Bool(BoolBinary::checked(op)?))
        }
        (op, Domain::Real, Domain::Real, Domain::Real) => RealBinary::checked(op)
            .map(Binary::Real)
            .or_else(|| CheckedBinary::from_core(op).map(Binary::CheckedReal)),
        (op @ (Equal | NotEqual | Lt | Le | Gt | Ge), Domain::Bool, Domain::Real, Domain::Real) => {
            Some(Binary::Compare(op))
        }
        _ => None,
    }
}

/// Re-derive every instruction from its original HIR node. This verifier
/// does not consult dynamic cell tags for type or overload selection.
pub(super) fn source(p: &HirProgram, id: ExprId) -> Option<Source> {
    classify(p, id, literal, true)
}

/// A pure metadata probe never decodes literal bytes or admits callbacks.
/// Even a classified load may be unavailable at the eventual schedule point.
pub(super) fn source_meta(p: &HirProgram, id: ExprId) -> Option<Source<()>> {
    classify(
        p,
        id,
        |atom, domain| {
            matches!(
                (domain, atom),
                (Domain::Real, Literal::Integer(_) | Literal::Numeric(_))
                    | (Domain::Bool, Literal::Bool(_))
            )
            .then_some(())
        },
        false,
    )
}

fn classify<L>(
    p: &HirProgram,
    id: ExprId,
    literal: impl FnOnce(&Literal, Domain) -> Option<L>,
    allow_callback: bool,
) -> Option<Source<L>> {
    use CoreOp::*;
    let node = p.arena.get(id.0)?;
    let (domain, dense) = type_shape(&node.ty)?;
    // These concrete leaves and kernels never specialize functions or carry
    // table/layout/callee evidence.
    if node.callee_type.is_some() || node.table_schema.is_some() {
        return None;
    }
    match &node.kind {
        ExprKind::Load(symbol) if node.lift_mode.is_none() && node.evidence.is_none() => {
            Some(Source::Load(*symbol))
        }
        ExprKind::Literal(v) if !dense && node.lift_mode.is_none() && node.evidence.is_none() => {
            Some(Source::Literal(literal(v, domain)?))
        }
        ExprKind::Call(Target::Builtin(op), ids) if dense => {
            let spec = for_operation(*op)?;
            if ids.len() != spec.arity || ids.iter().any(|child| child.0 >= id.0) {
                return None;
            }
            if let (Map | ArrayMap, [callback, input]) = (*op, ids.as_slice()) {
                if !allow_callback
                    || node.lift_mode.is_some()
                    || !matches!(domain, Domain::Real | Domain::Bool)
                    || p.arena.get(input.0)?.ty != node.ty
                    || !matches!(&node.evidence, Some(Operation::Builtin(name)) if crate::builtins::lookup(name).and_then(|entry| entry.op) == Some(*op))
                {
                    return None;
                }
                let callback = Callback::source(p, *callback, node.ty.array_element()?)?;
                // Reject known partial and unsupported operations before
                // lowering the rest of the region. Loads need a ready value.
                if matches!(callback.target, Mapper::Core(_)) {
                    callback.kernel(domain, |_| None)?;
                }
                return Some(Source::Map(callback, *input));
            }
            let left = &p.arena.get(ids.first()?.0)?.ty;
            let right = ids.get(1).and_then(|x| p.arena.get(x.0)).map(|x| &x.ty);
            let contract = match right {
                Some(right) => spec.execution_contract(&[left, right], &node.ty, node.lift_mode),
                None => spec.execution_contract(&[left], &node.ty, node.lift_mode),
            };
            if contract.effect != Effect::Pure
                || contract.callbacks != CallbackBehavior::NoCallbacks
                || contract.returns_recoverable_failure
            {
                return None;
            }
            // Partial pure kernels still require proof of ordered replay.
            let (ld, la) = type_shape(left)?;
            let rd = right.map(type_shape).unwrap_or(Some((ld, false)))?.0;

            let requires_numeric = matches!(op, Add | Sub | Mul | Div | Negate | Abs);
            match &node.evidence {
                Some(Operation::Numeric { operator, result }) => {
                    if !requires_numeric
                        || result != &node.ty
                        || crate::builtins::lookup(operator)?.op != Some(*op)
                    {
                        return None;
                    }
                }
                Some(Operation::Builtin(operator)) => {
                    if requires_numeric || crate::builtins::lookup(operator)?.op != Some(*op) {
                        return None;
                    }
                }
                None if requires_numeric => return None,
                _ => {}
            }
            if let (op @ (Sum | All | Any), [item]) = (*op, ids.as_slice()) {
                if node.lift_mode.is_some() || !la || left != &node.ty {
                    return None;
                }
                let reduce = match (op, domain) {
                    (Sum, Domain::Real) => Reduction::Sum,
                    (All, Domain::Bool) => Reduction::All,
                    (Any, Domain::Bool) => Reduction::Any,
                    _ => return None,
                };
                return Some(Source::Reduce(reduce, *item));
            }
            let lift = LiftMode::for_operands(left, right).ok()?;
            if node.lift_mode != Some(lift)
                || !matches!(
                    lift,
                    LiftMode::LeftArray | LiftMode::RightArray | LiftMode::ArrayPair
                )
            {
                return None;
            }
            match ids.as_slice() {
                [x] => Some(Source::Unary(unary(*op, domain, ld)?, *x)),
                [a, b] => Some(Source::Binary(binary(*op, domain, ld, rd)?, *a, *b)),
                _ => None,
            }
        }
        _ => None,
    }
}
