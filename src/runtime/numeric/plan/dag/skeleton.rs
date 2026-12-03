//! Read-only, callback-free packed plan metadata. This tape uses private
//! occurrence slots, not VM registers. It never reads an operand, decodes a
//! literal, makes a shape/work claim, or selects an execution backend.
use super::{
    kernel::{self, Domain, Source},
    proof::LIMIT,
};
use crate::hir::{ExecutionIr, ExprId, ExprKind, HirProgram, LiftMode, Target};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Slot(u8);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Window {
    first: u8,
    width: u8,
}

impl Window {
    fn at(first: usize, width: usize) -> Option<Self> {
        first.checked_add(width).filter(|&end| end < LIMIT)?;
        Some(Self {
            first: u8::try_from(first).ok()?,
            width: u8::try_from(width).ok()?,
        })
    }

    fn range(self) -> std::ops::Range<usize> {
        let first = usize::from(self.first);
        first..first + usize::from(self.width)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stage {
    origin: ExprId,
    source: Source<()>,
    domain: Domain,
    dense: bool,
    lift: Option<LiftMode>,
    operands: Window,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Tape {
    stages: Vec<Stage>,
    links: Vec<Slot>,
}

impl Tape {
    fn build(p: &HirProgram, root: ExprId) -> Option<Self> {
        let mut tape = Self::default();
        tape.emit(p, root, 0)?;
        tape.ready_topology().then_some(tape)
    }

    fn emit(&mut self, p: &HirProgram, id: ExprId, depth: usize) -> Option<Slot> {
        if self.stages.len() >= LIMIT || depth >= LIMIT {
            return None;
        }
        let source = kernel::source_meta(p, id)?;
        if depth != 0 && matches!(source, Source::Reduce(..)) {
            return None;
        }
        let node = p.arena.get(id.0)?;
        let (domain, dense) = kernel::type_shape(&node.ty)?;
        let mut children = [None; 2];
        for (place, id) in children
            .iter_mut()
            .zip(source.operands().into_iter().flatten())
        {
            *place = Some(self.emit(p, id, depth + 1)?);
        }
        let links = children.into_iter().flatten();
        let window = Window::at(self.links.len(), links.clone().count())?;
        self.links.extend(links);
        let root = self.stages.len();
        if root >= LIMIT {
            return None;
        }
        self.stages.push(Stage {
            origin: id,
            source,
            domain,
            dense,
            lift: node.lift_mode,
            operands: window,
        });
        Some(Slot(u8::try_from(root).ok()?))
    }

    /// Mirror only the shape-independent part of ready-region admission. An
    /// evaluated leaf or stage can still decline for ordinary runtime
    /// reasons (including no ready value, physical layout, or limits).
    fn ready_topology(&self) -> bool {
        let Some(root) = self.stages.last() else {
            return false;
        };
        let mut kernels = 0;
        let mut fork = matches!(root.source, Source::Reduce(..));
        let mut checked_real = false;
        for stage in &self.stages {
            checked_real |= stage.source.checked_real();
            match stage.source {
                Source::Binary(..) => {
                    kernels += 1;
                    fork |= self
                        .links
                        .get(stage.operands.range())
                        .is_some_and(|inputs| {
                            matches!(inputs, [a, b]
                            if [a, b].into_iter().all(|slot| self.stages
                                .get(usize::from(slot.0)).is_some_and(|child| child.dense)))
                        });
                }
                Source::Unary(..) | Source::Reduce(..) => kernels += 1,
                Source::Load(_) | Source::Literal(()) => {}
                Source::Map(..) => return false,
            }
        }
        root.dense && kernels >= 2 && (fork || checked_real)
    }

    fn verify(&self, p: &HirProgram, root: ExprId) -> Option<()> {
        if self.stages.len() > LIMIT || self.links.len() >= LIMIT {
            return None;
        }
        let mut verifier = Verifier {
            tape: self,
            stage: 0,
            link: 0,
        };
        verifier.walk(p, root, 0)?;
        (verifier.stage == self.stages.len()
            && verifier.link == self.links.len()
            && self.ready_topology())
        .then_some(())
    }
}

/// Walk independently admitted source edges, never the claimed tape edges.
/// Each authored occurrence is reconstructed, including repeated operands.
struct Verifier<'a> {
    tape: &'a Tape,
    stage: usize,
    link: usize,
}

impl Verifier<'_> {
    fn walk(&mut self, p: &HirProgram, id: ExprId, depth: usize) -> Option<Slot> {
        if depth >= LIMIT {
            return None;
        }
        let expected = kernel::source_meta(p, id)?;
        if depth != 0 && matches!(expected, Source::Reduce(..)) {
            return None;
        }
        let node = p.arena.get(id.0)?;
        let authored = match &node.kind {
            ExprKind::Call(Target::Builtin(_), children) => children.as_slice(),
            ExprKind::Literal(_) | ExprKind::Load(_) => &[],
            _ => return None,
        };
        // Do not trust the lowerer's kernel decomposition to retain source
        // order. Establish the equality against the original call edge list.
        if authored.len() > 2
            || !expected
                .operands()
                .into_iter()
                .flatten()
                .eq(authored.iter().copied())
        {
            return None;
        }
        let mut children = [None; 2];
        for (place, &child) in children.iter_mut().zip(authored) {
            *place = Some(self.walk(p, child, depth + 1)?);
        }

        let Stage {
            origin,
            source,
            domain,
            dense,
            lift,
            operands,
        } = *self.tape.stages.get(self.stage)?;
        let children = children.into_iter().flatten();
        let window = Window::at(self.link, children.clone().count())?;
        if origin != id
            || source != expected
            || kernel::type_shape(&node.ty)? != (domain, dense)
            || lift != node.lift_mode
            || window != operands
            || !self
                .tape
                .links
                .get(window.range())?
                .iter()
                .copied()
                .eq(children)
        {
            return None;
        }
        self.link = window.range().end;
        let slot = Slot(u8::try_from(self.stage).ok()?);
        self.stage += 1;
        Some(slot)
    }
}

pub(in crate::hir_eval) fn describe_pure(
    ir: ExecutionIr<'_>,
    root: ExprId,
) -> Option<(usize, usize)> {
    let p = ir.program();
    let tape = Tape::build(p, root)?;
    tape.verify(p, root)?;
    Some((tape.stages.len(), tape.links.len()))
}

#[cfg(test)]
mod tests;
