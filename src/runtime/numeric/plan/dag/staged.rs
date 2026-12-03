//! Checked regions with one evaluated boundary. The authored stage schedule
//! is kept separately from the packed lane instructions: a rejected layout
//! resumes at the first dependent operation, not at the already-run input.
use super::{
    execute,
    kernel::{self, Binary, BoolBinary, Domain, Lane, Unary},
};
use crate::{
    core::operation::Operation,
    hir::{CoreOp, ExprId, ExprKind, HirProgram, LiftMode, Target},
    hir_eval::{array, packed, resources, Eval, R, V},
    types::{Prim, Type},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Unary(Unary),
    RightLiteral {
        op: Binary,
        literal: ExprId,
        value: Lane,
    },
}

impl Step {
    fn literal(self) -> Option<ExprId> {
        match self {
            Self::Unary(_) => None,
            Self::RightLiteral { literal, .. } => Some(literal),
        }
    }

    fn real(self, x: f64) -> f64 {
        match self {
            Self::Unary(Unary::Real(op)) => op.apply(x),
            Self::Unary(Unary::ToReal) => x,
            Self::RightLiteral {
                op: Binary::Real(op),
                value: Lane::Real(bits),
                ..
            } => op.apply(x, f64::from_bits(bits)),
            _ => unreachable!("checked real region"),
        }
    }

    fn boolean(self, x: bool) -> bool {
        match self {
            Self::Unary(Unary::Not) => !x,
            Self::RightLiteral {
                op: Binary::Bool(op),
                value: Lane::Bool(value),
                ..
            } => op.apply(x, value),
            _ => unreachable!("checked Boolean region"),
        }
    }
}

#[derive(Clone, Copy)]
struct Stage {
    id: ExprId,
    input: ExprId,
    op: CoreOp,
    step: Step,
}

impl Stage {
    /// A syntactic stage either belongs to this region or ends it. Its
    /// evidence is checked separately so malformed edges cannot turn into
    /// apparently legal evaluated boundaries.
    fn source(p: &HirProgram, id: ExprId) -> Option<Self> {
        let node = p.arena.get(id.0)?;
        if node.lift_mode != Some(LiftMode::LeftArray) {
            return None;
        }
        let ExprKind::Call(Target::Builtin(op), operands) = &node.kind else {
            return None;
        };
        let [input, ..] = operands.as_slice() else {
            return None;
        };
        let (domain, true) = kernel::type_shape(&node.ty)? else {
            return None;
        };
        if p.arena.get(input.0)?.ty != node.ty || !matches!(domain, Domain::Real | Domain::Bool) {
            return None;
        }
        let step = match operands.as_slice() {
            [_] => {
                let op = kernel::unary(*op, domain, domain)?;
                // This plan runs a committed input once; do not speculate
                // past a numeric failure in an earlier whole-array stage.
                if matches!(op, Unary::CheckedReal(_)) {
                    return None;
                }
                Step::Unary(op)
            }
            [_, literal] => {
                let node = p.arena.get(literal.0)?;
                let ExprKind::Literal(value) = &node.kind else {
                    return None;
                };
                let value = kernel::literal(value, domain)?;
                let op = kernel::binary(*op, domain, domain, domain)?;
                match (op, value) {
                    (Binary::Bool(BoolBinary::And | BoolBinary::Or), Lane::Bool(_)) => {}
                    (Binary::Real(op), Lane::Real(bits))
                        if node.ty == Type::Prim(Prim::R)
                            && op.total_with_right(f64::from_bits(bits)) => {}
                    _ => return None,
                }
                Step::RightLiteral {
                    op,
                    literal: *literal,
                    value,
                }
            }
            _ => return None,
        };
        Some(Self {
            id,
            input: *input,
            op: *op,
            step,
        })
    }

    fn valid(self, p: &HirProgram, array_type: &Type) -> bool {
        let node = p.node(self.id);
        if self.id.0 <= self.input.0 || &node.ty != array_type {
            return false;
        }
        if let Some(literal) = self.step.literal() {
            if literal.0 >= self.id.0 || Some(&p.node(literal).ty) != array_type.array_element() {
                return false;
            }
        }
        match &node.evidence {
            Some(Operation::Numeric { result, .. }) => result == array_type,
            _ => !matches!(
                self.op,
                CoreOp::Negate
                    | CoreOp::Abs
                    | CoreOp::Add
                    | CoreOp::Sub
                    | CoreOp::Mul
                    | CoreOp::Div
            ),
        }
    }
}

pub(super) struct Region {
    /// Lexical descent; stage completion and lane execution reverse it.
    stages: Vec<Stage>,
    leaf: ExprId,
    domain: Domain,
}

impl Region {
    pub(super) fn admit(p: &HirProgram, root: ExprId, remaining: usize) -> Option<Self> {
        if remaining < 2 {
            return None;
        }
        let outer = Stage::source(p, root)?;
        let inner = Stage::source(p, outer.input)?;
        let array_type = &p.node(root).ty;
        let (domain, true) = kernel::type_shape(array_type)? else {
            return None;
        };
        if !outer.valid(p, array_type) || !inner.valid(p, array_type) {
            return None;
        }
        let mut stages = vec![outer, inner];
        let mut leaf = inner.input;
        while let Some(stage) = Stage::source(p, leaf) {
            if stages.len() == remaining || !stage.valid(p, array_type) {
                return None;
            }
            stages.push(stage);
            leaf = stage.input;
        }
        Some(Self {
            stages,
            leaf,
            domain,
        })
    }

    pub(super) fn run(self, eval: &mut Eval<'_>, env: usize) -> R<V> {
        let p = eval.p;
        let base_depth = eval.depth;
        // The evaluator already charged entry of the outermost call.
        for stage in &self.stages[1..] {
            eval.tick(p.node(stage.id).span)?;
        }
        let mut value = at_depth(eval, base_depth + (self.stages.len() - 1) as u16, |eval| {
            eval.eval(self.leaf, env)
        })?;

        if let V::Dense(input) = &value {
            if has_headroom(input) {
                let span = p.node(self.stages[0].id).span;
                match self.domain {
                    Domain::Real => {
                        if let Some(cells) = packed::real_cells(input) {
                            self.charge_stages(eval, env, input.len())?;
                            return execute::emit_real(
                                input,
                                cells,
                                self.negation_parity(),
                                |x| self.real(x),
                                span,
                            );
                        }
                    }
                    Domain::Bool => {
                        if let Some(cells) = packed::bool_cells(input) {
                            self.charge_stages(eval, env, input.len())?;
                            return execute::emit_bool(
                                input,
                                cells,
                                (self.boolean(false), self.boolean(true)),
                                span,
                            );
                        }
                    }
                    _ => unreachable!("checked packed-region domain"),
                }
            }
        }

        // The input above has committed; do not restart the evaluator at
        // the root. Core dispatch keeps its original depth, work and span.
        for (index, stage) in self.stages.iter().enumerate().rev() {
            let node = p.node(stage.id);
            value = at_depth(eval, base_depth + index as u16, |eval| {
                let mut args = vec![value];
                if let Some(rhs) = stage.step.literal() {
                    args.push(eval.eval(rhs, env)?);
                }
                eval.core(stage.op, args, &node.ty, None, node.lift_mode, node.span)
            })?;
        }
        Ok(value)
    }

    fn charge_stages(&self, eval: &mut Eval<'_>, env: usize, len: usize) -> R<()> {
        let base_depth = eval.depth;
        for (index, stage) in self.stages.iter().enumerate().rev() {
            if let Some(rhs) = stage.step.literal() {
                at_depth(eval, base_depth + index as u16, |eval| eval.eval(rhs, env))?;
            }
            let span = eval.p.node(stage.id).span;
            eval.tick(span)?;
            eval.charge_work(len, span)?;
        }
        Ok(())
    }

    fn negation_parity(&self) -> Option<bool> {
        use crate::hir_eval::numeric::TotalRealUnary;
        self.stages
            .iter()
            .all(|s| s.step == Step::Unary(Unary::Real(TotalRealUnary::Negate)))
            .then_some(self.stages.len() % 2 != 0)
    }

    fn real(&self, initial: f64) -> f64 {
        self.stages
            .iter()
            .rev()
            .fold(initial, |x, s| s.step.real(x))
    }

    fn boolean(&self, initial: bool) -> bool {
        self.stages
            .iter()
            .rev()
            .fold(initial, |x, s| s.step.boolean(x))
    }
}

fn at_depth<T>(eval: &mut Eval<'_>, depth: u16, run: impl FnOnce(&mut Eval<'_>) -> R<T>) -> R<T> {
    let saved = eval.depth;
    eval.depth = depth;
    let result = run(eval);
    eval.depth = saved;
    result
}

fn has_headroom(input: &array::Dense) -> bool {
    // The evaluated input is live. Leave room for intermediate, reference
    // and output storage; otherwise complete the ordinary checked schedule.
    array::checked_volume(input.shape()) == Ok(input.len())
        && input
            .len()
            .checked_mul(3 * std::mem::size_of::<V>())
            .is_some_and(|bytes| bytes <= resources::available_memory())
}

/// Shallow inspection only, not a guarantee of runtime admission.
pub(super) fn has_prefix(p: &HirProgram, root: ExprId) -> bool {
    let Some(outer) = Stage::source(p, root) else {
        return false;
    };
    let ty = &p.node(root).ty;
    outer.valid(p, ty) && Stage::source(p, outer.input).is_some_and(|inner| inner.valid(p, ty))
}

#[cfg(test)]
mod tests;
