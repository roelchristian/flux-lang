//! Bounded occurrence lowering and a second pass over evaluation order,
//! metadata, work, and lifetime accounting. No language expression runs.
use super::{
    kernel::{self, Domain, Lane, Source, Unary},
    layout::{Reader, Shape},
};
use crate::{
    hir::{ExprId, HirProgram},
    hir_eval::{array::Dense, engine::NATIVE_LEAF_DEPTH_CEILING, resources, subtract_work, V},
    resolve::SymbolId,
};

pub(super) const LIMIT: usize = 32;

#[derive(Clone, Copy)]
pub(super) enum Input<'a> {
    Scalar(Lane),
    Dense(&'a Dense),
}

#[derive(Clone, Copy)]
pub(super) struct Stage<'a> {
    pub(super) id: ExprId,
    pub(super) source: Source,
    pub(super) domain: Domain,
    pub(super) shape: Option<Shape>,
    pub(super) children: [Option<usize>; 2],
    pub(super) input: Option<Input<'a>>,
    pub(super) mapper: Option<Unary>,
}

impl Input<'_> {
    fn same(self, other: Self) -> bool {
        match (self, other) {
            (Self::Scalar(a), Self::Scalar(b)) => a == b,
            (Self::Dense(a), Self::Dense(b)) => std::ptr::eq(a, b),
            _ => false,
        }
    }

    fn shape(self) -> Option<Option<Shape>> {
        match self {
            Self::Scalar(_) => Some(None),
            Self::Dense(dense) => {
                let shape = Shape::new(dense.shape())?;
                (shape.len == dense.len()).then_some(Some(shape))
            }
        }
    }
}

pub(super) struct Candidate<'a> {
    pub(super) slots: [Option<Stage<'a>>; LIMIT],
    pub(super) count: usize,
    pub(super) root: usize,
}

impl<'a> Candidate<'a> {
    pub(super) fn new(
        p: &HirProgram,
        id: ExprId,
        lookup: impl Fn(SymbolId) -> Option<&'a V>,
    ) -> Option<Self> {
        let mut plan = Self {
            slots: [None; LIMIT],
            count: 0,
            root: 0,
        };
        plan.root = plan.descend(p, id, &lookup, 0)?;
        Some(plan)
    }

    fn stage(&self, slot: usize) -> Option<Stage<'a>> {
        self.slots.get(slot).copied().flatten()
    }

    fn descend(
        &mut self,
        p: &HirProgram,
        id: ExprId,
        lookup: &impl Fn(SymbolId) -> Option<&'a V>,
        depth: usize,
    ) -> Option<usize> {
        // A deeply left-nested expression may not yet have appended any
        // postorder slots, so independently cap its recursive descent.
        if self.count >= LIMIT || depth >= LIMIT {
            return None;
        }
        let (domain, dense) = kernel::type_shape(&p.arena.get(id.0)?.ty)?;
        let source = kernel::source(p, id)?;
        if depth != 0 && matches!(source, Source::Reduce(..)) {
            return None;
        }
        let mut children = [None; 2];
        for (slot, operand) in children.iter_mut().zip(source.operands()) {
            if let Some(operand) = operand {
                *slot = Some(self.descend(p, operand, lookup, depth + 1)?);
            }
        }
        let mapper = match source {
            Source::Map(callback, _) => Some(callback.kernel(domain, lookup)?),
            _ => None,
        };
        let input = read_input(source, domain, dense, lookup)?;
        let shape = self.output_shape(source, children, input)?;
        if shape.is_some() != dense {
            return None;
        }
        let slot = self.count;
        *self.slots.get_mut(slot)? = Some(Stage {
            id,
            source,
            domain,
            shape,
            children,
            input,
            mapper,
        });
        self.count += 1;
        Some(slot)
    }

    fn shape_at(&self, slot: Option<usize>) -> Option<Option<Shape>> {
        slot.and_then(|slot| self.stage(slot))
            .map(|stage| stage.shape)
    }

    fn output_shape(
        &self,
        source: Source,
        children: [Option<usize>; 2],
        input: Option<Input<'_>>,
    ) -> Option<Option<Shape>> {
        match source {
            Source::Load(_) | Source::Literal(_) => input?.shape(),
            Source::Unary(..) | Source::Map(..) => self.shape_at(children[0]),
            Source::Binary(..) => {
                match (self.shape_at(children[0])?, self.shape_at(children[1])?) {
                    (Some(a), Some(b)) => Some(Some(Shape::broadcast(a, b)?)),
                    (Some(a), None) | (None, Some(a)) => Some(Some(a)),
                    (None, None) => None,
                }
            }
            Source::Reduce(..) => Some(Some(self.shape_at(children[0])??.remove_last()?.0)),
        }
    }

    pub(super) fn validate(
        &self,
        p: &HirProgram,
        id: ExprId,
        fuel: usize,
        depth: u16,
        max_depth: u16,
        lookup: impl Fn(SymbolId) -> Option<&'a V>,
    ) -> Option<Checked> {
        let root = self.stage(self.root)?;
        let result = root.shape?;
        if root.id != id || self.root.checked_add(1)? != self.count {
            return None;
        }
        let (run_shape, width, lane_root) = if let Source::Reduce(_, _) = root.source {
            let child = root.children[0]?;
            let stage = self.stage(child)?;
            let shape = stage.shape?;
            // For a lone already-packed real map with a strided input, the
            // materializing path uses a tight reader and ordered contiguous
            // reduction. Avoid replacing it with more costly tiled gathers.
            if matches!(stage.mapper, Some(Unary::Real(op)) if op.has_packed_map())
                && matches!(
                    stage.children[0].and_then(|slot| self.stage(slot)?.input),
                    Some(Input::Dense(input)) if shape.len != 0 && input.real_slice().is_none()
                )
            {
                return None;
            }
            (shape, shape.remove_last()?.1, child)
        } else {
            (result, 0, self.root)
        };
        let mut proof = Walk {
            fuel,
            max_depth,
            next: 0,
            live: 0,
            headroom: resources::available_memory(),
            kernels: 0,
            fork: false,
            mapped: false,
            checked_real: false,
            run_shape,
        };
        self.visit(p, self.root, depth, true, &mut proof, &lookup)?;
        if proof.next != self.count
            || proof.kernels < 2
            || (!proof.fork && !proof.mapped && !proof.checked_real && lane_root == self.root)
        {
            return None;
        }
        Some(Checked {
            fuel: proof.fuel,
            run_shape,
            result,
            width,
            lane_root,
            domain: root.domain,
            callbacks: proof.mapped,
        })
    }

    fn visit(
        &self,
        p: &HirProgram,
        slot: usize,
        depth: u16,
        root: bool,
        proof: &mut Walk,
        lookup: &impl Fn(SymbolId) -> Option<&'a V>,
    ) -> Option<usize> {
        let stage = self.stage(slot)?;
        let checked = kernel::source(p, stage.id)?;
        if checked != stage.source
            || kernel::type_shape(&p.arena.get(stage.id.0)?.ty)?
                != (stage.domain, stage.shape.is_some())
            || depth > proof.max_depth
            || (!root && matches!(stage.source, Source::Reduce(..)))
        {
            return None;
        }
        if !root {
            subtract_work(&mut proof.fuel, 1).ok()?;
        }
        if let Source::Map(callback, _) = checked {
            // The function expression is evaluated before the array operand,
            // at the same depth as that operand. No application has run yet.
            if depth >= proof.max_depth
                || depth > NATIVE_LEAF_DEPTH_CEILING
                || stage.mapper != Some(callback.kernel(stage.domain, lookup)?)
            {
                return None;
            }
            subtract_work(&mut proof.fuel, 1).ok()?;
            proof.mapped = true;
        } else if stage.mapper.is_some() {
            return None;
        }
        let mut siblings = 0usize;
        for (child, id) in stage.children.into_iter().zip(checked.operands()) {
            match (child, id) {
                (Some(child), Some(id)) if child < slot && self.stage(child)?.id == id => {
                    let bytes =
                        self.visit(p, child, depth.checked_add(1)?, false, proof, lookup)?;
                    siblings = siblings.checked_add(bytes)?;
                }
                (None, None) => {}
                _ => return None,
            }
        }
        if slot != proof.next {
            // Every ordinary syntactic occurrence owns an instruction. No
            // CSE, initially, even when two operands refer to the same ID.
            return None;
        }
        proof.next += 1;
        if self.output_shape(checked, stage.children, stage.input)? != stage.shape {
            return None;
        }
        let expected = read_input(checked, stage.domain, stage.shape.is_some(), lookup)?;
        match (expected, stage.input) {
            (Some(expected), Some(observed)) if expected.same(observed) => return Some(0),
            (None, None) => {}
            _ => return None,
        }
        let volume = match checked {
            Source::Literal(_) | Source::Load(_) => return None,
            Source::Reduce(_, _) => {
                // Dense overload dispatch ticks at witnessed_core and at
                // array::apply before the intrinsic's own logical work.
                subtract_work(&mut proof.fuel, 1).ok()?;
                let len = stage.shape?.len;
                if len == 0 {
                    0
                } else {
                    proof.run_shape.len.checked_add(len)?
                }
            }
            Source::Map(..) => {
                let len = stage.shape?.len;
                if len != proof.run_shape.len {
                    return None;
                }
                // Witness dispatch and array::apply each tick once. After
                // that, each saturated primitive callback charges one
                // application and one scalar op, even when not executed.
                subtract_work(&mut proof.fuel, 1).ok()?;
                len.checked_mul(2)?
            }
            Source::Binary(..) | Source::Unary(..) => {
                if stage.input.is_some() {
                    return None;
                }
                // A partial real chain is not eligible for the committed
                // staged schedule. A ready chain can still retry on fault.
                proof.checked_real |= checked.checked_real();
                if let Source::Binary(..) = checked {
                    proof.fork |= self.shape_at(stage.children[0])?.is_some()
                        && self.shape_at(stage.children[1])?.is_some();
                }
                let len = stage.shape?.len;
                // Repeating a small computed branch across a larger output
                // could make a failed speculative attempt do unbounded
                // extra work. Broadcast leaf readers only in this revision.
                if len != proof.run_shape.len {
                    return None;
                }
                len
            }
        };
        proof.kernels += 1;
        subtract_work(&mut proof.fuel, 1).ok()?;
        subtract_work(&mut proof.fuel, volume).ok()?;
        let bytes = stage.shape?.len.checked_mul(std::mem::size_of::<V>())?;
        proof.live = proof.live.checked_add(bytes)?;
        if proof.live > proof.headroom {
            return None;
        }
        proof.live = proof.live.checked_sub(siblings)?;
        Some(bytes)
    }
}

fn read_input<'a>(
    source: Source,
    domain: Domain,
    dense: bool,
    lookup: &impl Fn(SymbolId) -> Option<&'a V>,
) -> Option<Option<Input<'a>>> {
    Some(match source {
        Source::Literal(value) => Some(Input::Scalar(value)),
        Source::Load(symbol) => Some(match (lookup(symbol)?, domain, dense) {
            (_, Domain::Integer | Domain::Natural, _)
                if resources::limits().max_exact_bits < 64 =>
            {
                return None
            }
            (V::Dense(d), _, true) if Reader::has_dense_storage(d, domain) => Input::Dense(d),
            (V::Real(x), Domain::Real, false) => Input::Scalar(Lane::real(*x)?),
            (V::Bool(x), Domain::Bool, false) => Input::Scalar(Lane::Bool(*x)),
            _ => return None,
        }),
        _ => None,
    })
}

struct Walk {
    fuel: usize,
    max_depth: u16,
    next: usize,
    live: usize,
    headroom: usize,
    kernels: usize,
    fork: bool,
    mapped: bool,
    checked_real: bool,
    run_shape: Shape,
}

pub(super) struct Checked {
    pub(super) fuel: usize,
    pub(super) run_shape: Shape,
    pub(super) result: Shape,
    pub(super) width: usize,
    pub(super) lane_root: usize,
    pub(super) domain: Domain,
    pub(super) callbacks: bool,
}
