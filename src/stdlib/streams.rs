//! Immutable, replayable lazy sequences. Only a terminal stage opens a
//! cursor; every value entering a stage has been pulled from its predecessor.
use super::{
    engine::type_heap_bytes,
    error, exact_binary, exact_index, invariant,
    resources::{self, MemoryReservation, SharedValues, TrackedVec},
    Domain, Eval, Exact, R, V,
};
use crate::{
    hir::{CoreOp, Span},
    types::Type,
};
use std::{cell::RefCell, mem, rc::Rc};

#[path = "stream_composition.rs"]
mod composition;
use composition::{Merge, MergePolicy, Reader};

const STAGES: usize = 128;
const PLAN_NODES: usize = 4096;
// Admission happens after forming a candidate from two already bounded
// operands. Keep this metadata within a single machine-word allocation.
const _: () = {
    assert!(STAGES < u16::MAX as usize);
    assert!(2 * PLAN_NODES < u16::MAX as usize);
};

#[derive(Clone, Copy)]
struct PlanShape {
    depth: u16,
    chain: u16,
    nodes: u16,
}

impl PlanShape {
    const LEAF: Self = Self {
        depth: 0,
        chain: 0,
        nodes: 1,
    };

    fn then(self) -> Self {
        Self {
            depth: self.depth + 1,
            chain: self.chain + 1,
            nodes: self.nodes + 1,
        }
    }

    fn flat_map(self) -> Self {
        Self {
            depth: self.depth + 1,
            chain: 0,
            nodes: self.nodes + 1,
        }
    }

    fn merge(left: Self, right: Self) -> Self {
        // Both operand shapes already passed admission. Count each occurrence
        // even when the immutable branches share the same underlying plan.
        Self {
            depth: left.depth.max(right.depth) + 1,
            chain: 0,
            nodes: left.nodes + right.nodes + 1,
        }
    }
}

pub(in crate::hir_eval) struct Plan(Option<Box<Node>>);

struct Node {
    kind: Kind,
    span: Span,
    shape: PlanShape,
    _memory: MemoryReservation,
    next_drop: Option<Box<Node>>,
}

enum Kind {
    Sequence(SharedValues<V>),
    Range {
        first: V,
        count: usize,
    },
    Unfold {
        seed: V,
        callback: V,
        signature: Type,
    },
    Iterate {
        seed: V,
        callback: V,
        signature: Type,
    },
    Repeat(V),
    Merge(Merge),
    FlatMap {
        from: Rc<Plan>,
        callback: V,
        signature: Type,
    },
    Then {
        from: Rc<Plan>,
        step: Step,
    },
}

enum Step {
    Map { callback: V, signature: Type },
    Filter { callback: V, signature: Type },
    Take(usize),
    Drop(usize),
    TakeWhile { callback: V, signature: Type },
    Scan(Box<ScanSpec>),
    Batch(usize),
    Window(usize),
}

struct ScanSpec {
    seed: V,
    callback: V,
    signature: Type,
}

// Even unrelated plan roots may nest through sequence values or closures.
// Release the last owner iteratively, without walking or copying captures.
struct DropQueue {
    draining: bool,
    next: Option<Box<Node>>,
}

thread_local! {
    static DROPS: RefCell<DropQueue> = const { RefCell::new(DropQueue { draining: false, next: None }) };
}

impl Drop for Plan {
    fn drop(&mut self) {
        let Some(mut node) = self.0.take() else {
            return;
        };
        DROPS.with(|queue| {
            {
                let mut queue = queue.borrow_mut();
                node.next_drop = queue.next.take();
                queue.next = Some(node);
                if queue.draining {
                    return;
                }
                queue.draining = true;
            }
            loop {
                let node = {
                    let mut queue = queue.borrow_mut();
                    let Some(mut node) = queue.next.take() else {
                        queue.draining = false;
                        break;
                    };
                    queue.next = node.next_drop.take();
                    node
                };
                drop(node);
            }
        });
    }
}

impl Plan {
    fn node(&self) -> &Node {
        self.0.as_deref().expect("live stream plan")
    }

    fn make(
        shape: PlanShape,
        signature: Option<&Type>,
        span: Span,
        kind: impl FnOnce() -> Kind,
    ) -> R<V> {
        Self::make_with_extra(shape, signature, 0, span, kind)
    }

    fn make_with_extra(
        shape: PlanShape,
        signature: Option<&Type>,
        extra_bytes: usize,
        span: Span,
        kind: impl FnOnce() -> Kind,
    ) -> R<V> {
        if usize::from(shape.depth) > STAGES {
            return Err(error(span, "stream plan stage limit exceeded"));
        }
        if usize::from(shape.nodes) > PLAN_NODES {
            return Err(error(span, "stream plan source graph limit exceeded"));
        }
        let signature = signature
            .map(type_heap_bytes)
            .transpose()
            .map_err(|why| error(span, why))?
            .unwrap_or(0);
        let bytes = mem::size_of::<Node>()
            .checked_add(mem::size_of::<Plan>() + 2 * mem::size_of::<usize>())
            .and_then(|base| base.checked_add(signature))
            .and_then(|base| base.checked_add(extra_bytes))
            .ok_or_else(|| error(span, resources::TRACKED_MEMORY_LIMIT))?;
        let memory = resources::reserve(bytes).map_err(|why| error(span, why))?;
        Ok(V::Stream(Rc::new(Self(Some(Box::new(Node {
            kind: kind(),
            span,
            shape,
            _memory: memory,
            next_drop: None,
        }))))))
    }
}

enum State {
    Pass,
    Take(usize),
    Drop(usize),
    // None means the seed remains unrequested, even if upstream is empty.
    Scan(Option<V>),
    Buffer(TrackedVec<V>),
    // Window has no trailer. Keep the ring unallocated until its first item.
    Window(Option<Box<Window>>),
}

struct Window {
    values: TrackedVec<V>,
    head: usize,
    _memory: MemoryReservation,
}

impl Window {
    fn open(span: Span) -> R<Box<Self>> {
        let memory = resources::reserve_for::<Self>(1).map_err(|why| error(span, why))?;
        Ok(Box::new(Self {
            values: TrackedVec::new(),
            head: 0,
            _memory: memory,
        }))
    }

    fn advance(&mut self, width: usize, item: V, eval: &mut Eval<'_>, span: Span) -> R<Option<V>> {
        if self.values.len() < width {
            self.values
                .try_push_bounded(item, width)
                .map_err(|why| error(span, why))?;
            if self.values.len() < width {
                return Ok(None);
            }
        } else {
            self.values[self.head] = item;
            self.head += 1;
            if self.head == width {
                self.head = 0;
            }
        }
        // Copies and the retained buffer are charged independently. A
        // caller may keep an earlier snapshot while this cursor advances.
        eval.charge_work(width, span)?;
        let (tail, front) = self.values.split_at(self.head);
        let snapshot =
            SharedValues::try_collect(width, span, front.iter().chain(tail).cloned().map(Ok))?;
        Ok(Some(V::Sequence(snapshot)))
    }
}

struct Stage {
    plan: Rc<Plan>,
    state: State,
}

enum Pull {
    Source,
    Item(V),
    End,
}

enum PullStep {
    Ready(Pull),
    Callback(StageDemand),
}

#[derive(Default)]
struct PullInput {
    delivered: Option<Option<V>>,
    item: Option<(V, usize)>,
}

struct StageDemand {
    arguments: CollectArguments,
    resume: StageReturn,
}

struct StageReturn<Delivered = Option<Option<V>>> {
    owner: Rc<Plan>,
    index: usize,
    kept: Option<V>,
    delivered: Delivered,
}

impl<Delivered> StageReturn<Delivered> {
    fn callback(&self) -> R<(&V, &Type)> {
        let node = self.owner.node();
        match &node.kind {
            Kind::Then {
                step:
                    Step::Map {
                        callback,
                        signature,
                    }
                    | Step::Filter {
                        callback,
                        signature,
                    }
                    | Step::TakeWhile {
                        callback,
                        signature,
                    },
                ..
            } => Ok((callback, signature)),
            Kind::Iterate {
                callback,
                signature,
                ..
            }
            | Kind::Unfold {
                callback,
                signature,
                ..
            } => Ok((callback, signature)),
            Kind::Then {
                step: Step::Scan(scan),
                ..
            } => Ok((&scan.callback, &scan.signature)),
            _ => Err(invariant(node.span, "invalid stream callback owner")),
        }
    }

    fn with_delivery<Next>(self, delivered: Next) -> StageReturn<Next> {
        StageReturn {
            owner: self.owner,
            index: self.index,
            kept: self.kept,
            delivered,
        }
    }
}

impl StageReturn {
    fn accept(self, cursor: &mut Cursor, result: V) -> R<PullInput> {
        let span = self.owner.node().span;
        if matches!(
            self.owner.node().kind,
            Kind::Iterate { .. } | Kind::Unfold { .. }
        ) {
            if !Rc::ptr_eq(&cursor.source, &self.owner)
                || self.index != cursor.stages.len()
                || self.kept.is_some()
                || self.delivered.is_some()
                || cursor.source_state.is_some()
                || cursor.closed_before.is_some()
            {
                return Err(invariant(
                    span,
                    "stream generator returns to a foreign source",
                ));
            }
            let item = if matches!(self.owner.node().kind, Kind::Iterate { .. }) {
                cursor.source_state = Some(result.clone());
                Some((result, 0))
            } else {
                match result {
                    V::Optional(None) => {
                        cursor.closed_before = Some(0);
                        None
                    }
                    V::Optional(Some(next)) => {
                        let V::Tuple(items) = next.as_ref() else {
                            return Err(invariant(span, "stream unfold returned an invalid step"));
                        };
                        let [item, state] = &items[..] else {
                            return Err(invariant(span, "stream unfold returned an invalid step"));
                        };
                        cursor.source_state = Some(state.clone());
                        Some((item.clone(), 0))
                    }
                    _ => {
                        return Err(invariant(
                            span,
                            "stream unfold returned a non-optional value",
                        ))
                    }
                }
            };
            return Ok(PullInput {
                delivered: None,
                item,
            });
        }
        if cursor
            .stages
            .get(self.index)
            .is_none_or(|stage| !Rc::ptr_eq(&stage.plan, &self.owner))
        {
            return Err(invariant(
                span,
                "stream callback returns to a foreign stage",
            ));
        }
        let kind = &self.owner.node().kind;
        if matches!(
            kind,
            Kind::Then {
                step: Step::Scan(_),
                ..
            }
        ) {
            let State::Scan(accumulator) = &mut cursor.stages[self.index].state else {
                return Err(invariant(span, "stream scan returns to a non-scan state"));
            };
            if accumulator.is_some() || self.kept.is_some() {
                return Err(invariant(
                    span,
                    "stream scan returns before its element application",
                ));
            }
            *accumulator = Some(result.clone());
            return Ok(PullInput {
                delivered: self.delivered,
                item: Some((result, self.index + 1)),
            });
        }
        let closes = matches!(
            kind,
            Kind::Then {
                step: Step::TakeWhile { .. },
                ..
            }
        );
        let item = match (self.kept, result) {
            (None, value)
                if matches!(
                    kind,
                    Kind::Then {
                        step: Step::Map { .. },
                        ..
                    }
                ) =>
            {
                Some(value)
            }
            (Some(item), V::Bool(true)) => Some(item),
            (Some(_), V::Bool(false)) => {
                if closes {
                    cursor.closed_before = Some(self.index + 1);
                }
                None
            }
            _ => {
                return Err(invariant(
                    span,
                    if closes {
                        "stream takewhile returned a non-Boolean"
                    } else {
                        "stream filter returned a non-Boolean"
                    },
                ))
            }
        };
        Ok(PullInput {
            delivered: self.delivered,
            item: item.map(|value| (value, self.index + 1)),
        })
    }
}

struct Cursor {
    source: Rc<Plan>,
    stages: TrackedVec<Stage>,
    index: usize,
    // The next Unfold input or the most recent Iterate output.
    source_state: Option<V>,
    // The downstream-most scan with an unrequested seed. It can yield
    // before any upstream state is advanced, including another scan.
    pending_scan: Option<usize>,
    // Stages before this boundary cannot supply more items. Buffered stages
    // after it must still drain; buffers before a closed take must not.
    closed_before: Option<usize>,
}

impl Cursor {
    fn open(plan: &Rc<Plan>, eval: &mut Eval<'_>, span: Span) -> R<Self> {
        let mut source = plan.clone();
        let mut stages = TrackedVec::try_with_capacity(usize::from(source.node().shape.chain))
            .map_err(|why| error(span, why))?;
        while let Kind::Then { from, step } = &source.node().kind {
            eval.tick(source.node().span)?;
            let state = match step {
                Step::Take(n) => State::Take(*n),
                Step::Drop(n) => State::Drop(*n),
                Step::Scan(_) => State::Scan(None),
                Step::Batch(_) => State::Buffer(TrackedVec::new()),
                Step::Window(_) => State::Window(None),
                _ => State::Pass,
            };
            stages
                .try_push(Stage {
                    plan: source.clone(),
                    state,
                })
                .map_err(|why| error(span, why))?;
            source = from.clone();
        }
        stages.reverse();
        let pending_scan = stages
            .iter()
            .rposition(|stage| matches!(stage.state, State::Scan(None)));
        let closed_before = stages
            .iter()
            .rposition(|stage| matches!(stage.state, State::Take(0)))
            .map(|index| index + 1);
        let source_state = match &source.node().kind {
            Kind::Unfold { seed, .. } if closed_before.is_none() => Some(seed.clone()),
            _ => None,
        };
        Ok(Self {
            source,
            stages,
            index: 0,
            source_state,
            pending_scan,
            closed_before,
        })
    }

    fn source_value(&mut self, eval: &mut Eval<'_>) -> R<Option<V>> {
        let span = self.source.node().span;
        let item = match &self.source.node().kind {
            Kind::Sequence(values) => {
                let Some(value) = values.get(self.index) else {
                    return Ok(None);
                };
                eval.tick(span)?;
                value.clone()
            }
            Kind::Range { first, count } => {
                if self.index >= *count {
                    return Ok(None);
                }
                eval.tick(span)?;
                if self.index == 0 {
                    first.clone()
                } else {
                    // Calculate only the demanded element; a take must not
                    // trigger overflow/size failure on its unseen successor.
                    let offset = V::Exact(Exact::integer(self.index as i128, Domain::Natural));
                    exact_binary(CoreOp::Add, first, &offset, Domain::Natural)
                        .map_err(|why| error(span, why))?
                }
            }
            Kind::Unfold { .. } => return Ok(None),
            Kind::Iterate { seed, .. } => {
                eval.tick(span)?;
                debug_assert!(self.source_state.is_none());
                self.source_state = Some(seed.clone());
                return Ok(Some(seed.clone()));
            }
            Kind::Repeat(item) => {
                eval.tick(span)?;
                return Ok(Some(item.clone()));
            }
            Kind::Then { .. } | Kind::Merge(_) | Kind::FlatMap { .. } => {
                unreachable!("cursor has a simple root source")
            }
        };
        self.index += 1;
        Ok(Some(item))
    }

    fn scan_seed(&mut self, eval: &mut Eval<'_>) -> R<Option<(V, usize)>> {
        let start = self.closed_before.unwrap_or(0);
        let Some(index) = self.pending_scan.take().filter(|&i| i >= start) else {
            return Ok(None);
        };
        self.pending_scan = self.stages[start..index]
            .iter()
            .rposition(|stage| matches!(stage.state, State::Scan(None)))
            .map(|earlier| start + earlier);
        let stage = &mut self.stages[index];
        let plan = stage.plan.clone();
        let Kind::Then {
            step: Step::Scan(scan),
            ..
        } = &plan.node().kind
        else {
            unreachable!("checked pending scan")
        };
        let State::Scan(value) = &mut stage.state else {
            unreachable!("checked pending scan state")
        };
        eval.tick(plan.node().span)?;
        *value = Some(scan.seed.clone());
        Ok(Some((scan.seed.clone(), index + 1)))
    }

    fn pull(&mut self, eval: &mut Eval<'_>, delivered: Option<Option<V>>) -> R<Pull> {
        let mut input = PullInput {
            delivered,
            item: None,
        };
        loop {
            match self.drive(eval, input)? {
                PullStep::Ready(ready) => return Ok(ready),
                PullStep::Callback(StageDemand { arguments, resume }) => {
                    let (callback, signature) = resume.callback()?;
                    let span = resume.owner.node().span;
                    let value = match arguments {
                        CollectArguments::Unary(argument) => {
                            unary(eval, callback, signature, argument, span)?
                        }
                        CollectArguments::Dyadic([accumulator, item]) => {
                            let Kind::Then {
                                step: Step::Scan(scan),
                                ..
                            } = &resume.owner.node().kind
                            else {
                                return Err(invariant(
                                    span,
                                    "dyadic stream request has no scan owner",
                                ));
                            };
                            scan.advance(eval, accumulator, item, span)?
                        }
                    };
                    input = resume.accept(self, value)?;
                }
            }
        }
    }

    fn drive(&mut self, eval: &mut Eval<'_>, mut input: PullInput) -> R<PullStep> {
        'pull: loop {
            let (mut item, begin) = if let Some(continued) = input.item.take() {
                continued
            } else if let Some(seed) = self.scan_seed(eval)? {
                seed
            } else if self.closed_before.is_none() {
                let next = if matches!(
                    &self.source.node().kind,
                    Kind::Merge(_) | Kind::FlatMap { .. }
                ) {
                    let Some(next) = input.delivered.take() else {
                        return Ok(PullStep::Ready(Pull::Source));
                    };
                    next
                } else if matches!(
                    self.source.node().kind,
                    Kind::Iterate { .. } | Kind::Unfold { .. }
                ) && self.source_state.is_some()
                {
                    eval.tick(self.source.node().span)?;
                    let previous = self.source_state.take().expect("checked generator state");
                    return Ok(PullStep::Callback(StageDemand {
                        arguments: CollectArguments::Unary(previous),
                        resume: StageReturn {
                            owner: self.source.clone(),
                            index: self.stages.len(),
                            kept: None,
                            delivered: input.delivered,
                        },
                    }));
                } else {
                    self.source_value(eval)?
                };
                match next {
                    Some(item) => (item, 0),
                    None => {
                        self.closed_before = Some(0);
                        continue;
                    }
                }
            } else {
                // Flush incomplete batches in upstream order so any earlier
                // partial batch can still enter a later partial batch.
                let start = self.closed_before.expect("closed");
                let tail = &mut self.stages[start..];
                let Some((index, values)) =
                    tail.iter_mut()
                        .enumerate()
                        .find_map(|(i, stage)| match &mut stage.state {
                            State::Buffer(values) if !values.is_empty() => Some((i, values)),
                            _ => None,
                        })
                else {
                    return Ok(PullStep::Ready(Pull::End));
                };
                (freeze(values), start + index + 1)
            };
            for (offset, stage) in self.stages[begin..].iter_mut().enumerate() {
                let node = stage.plan.node();
                let Kind::Then { step, .. } = &node.kind else {
                    unreachable!("checked stream stage plan")
                };
                let span = node.span;
                eval.tick(span)?;
                match (step, &mut stage.state) {
                    (Step::Map { .. }, State::Pass) => {
                        return Ok(PullStep::Callback(StageDemand {
                            arguments: CollectArguments::Unary(item),
                            resume: StageReturn {
                                owner: stage.plan.clone(),
                                index: begin + offset,
                                kept: None,
                                delivered: input.delivered,
                            },
                        }));
                    }
                    (Step::Filter { .. } | Step::TakeWhile { .. }, State::Pass) => {
                        return Ok(PullStep::Callback(StageDemand {
                            arguments: CollectArguments::Unary(item.clone()),
                            resume: StageReturn {
                                owner: stage.plan.clone(),
                                index: begin + offset,
                                kept: Some(item),
                                delivered: input.delivered,
                            },
                        }));
                    }
                    (Step::Take(_), State::Take(left)) => {
                        debug_assert!(*left > 0);
                        *left -= 1;
                        if *left == 0 {
                            self.closed_before = Some(begin + offset + 1);
                        }
                    }
                    (Step::Drop(_), State::Drop(left)) => {
                        if *left > 0 {
                            *left -= 1;
                            continue 'pull;
                        }
                    }
                    (Step::Scan(_), State::Scan(accumulator)) => {
                        let previous = accumulator.take().expect("scan seed emitted first");
                        return Ok(PullStep::Callback(StageDemand {
                            arguments: CollectArguments::Dyadic([previous, item]),
                            resume: StageReturn {
                                owner: stage.plan.clone(),
                                index: begin + offset,
                                kept: None,
                                delivered: input.delivered,
                            },
                        }));
                    }
                    (Step::Batch(size), State::Buffer(values)) => {
                        values.try_push(item).map_err(|why| error(span, why))?;
                        if values.len() < *size {
                            continue 'pull;
                        }
                        item = freeze(values);
                    }
                    (Step::Window(width), State::Window(ring)) => {
                        if ring.is_none() {
                            *ring = Some(Window::open(span)?);
                        }
                        let ring = ring.as_mut().expect("window ring opened");
                        let Some(snapshot) = ring.advance(*width, item, eval, span)? else {
                            continue 'pull;
                        };
                        item = snapshot;
                    }
                    _ => unreachable!("checked stream cursor stage"),
                }
            }
            return Ok(PullStep::Ready(Pull::Item(item)));
        }
    }
}

/// An owned strict collect over a preflighted linear stream. The only way
/// to continue a yielded callback is to consume the exact cursor token.
pub(in crate::hir_eval) struct CollectCursor {
    reader: Cursor,
    values: TrackedVec<V>,
    span: Span,
}

pub(in crate::hir_eval) enum CollectStep {
    Done(V),
    Call {
        arguments: CollectArguments,
        pending: PendingCollect,
    },
}

/// Arguments to one immutable stage. A scan's two curried applications are
/// kept distinct by the VM adapter, including a prefix which executes code.
pub(in crate::hir_eval) enum CollectArguments {
    Unary(V),
    Dyadic([V; 2]),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::hir_eval) enum UnsupportedStreamSource {
    Unfold,
    Iterate,
    Merge,
    FlatMap,
}

pub(in crate::hir_eval) struct PendingCollect<Delivered = ()> {
    cursor: CollectCursor,
    resume: StageReturn<Delivered>,
}

// Layout used for the pre-ticket return packet's existing resource charge.
pub(in crate::hir_eval) type OriginalCollectLayout = PendingCollect<Option<Option<V>>>;

impl CollectCursor {
    /// Identify only a missing native source continuation. Malformed extent,
    /// callback evidence, cancellation and resource failures are not routes.
    pub(in crate::hir_eval) fn unsupported_source(
        plan: &Rc<Plan>,
        generic: bool,
    ) -> Option<(UnsupportedStreamSource, Span)> {
        let mut node = plan;
        for _ in 0..=STAGES {
            let current = node.node();
            let protocol = match &current.kind {
                Kind::Sequence(_) | Kind::Range { .. } | Kind::Repeat(_) => return None,
                Kind::Then { from, .. } => {
                    node = from;
                    continue;
                }
                Kind::Unfold { .. } | Kind::Iterate { .. } if generic => return None,
                Kind::Unfold { .. } => UnsupportedStreamSource::Unfold,
                Kind::Iterate { .. } => UnsupportedStreamSource::Iterate,
                Kind::Merge(_) => UnsupportedStreamSource::Merge,
                Kind::FlatMap { .. } => UnsupportedStreamSource::FlatMap,
            };
            return Some((protocol, current.span));
        }
        None
    }

    /// Validate the entire immutable plan, including undemanded stages,
    /// before creating a reader or consuming any input. The source image
    /// proves this plan is owned; a mismatch is fatal, never a fallback.
    pub(in crate::hir_eval) fn open(
        plan: &Rc<Plan>,
        eval: &mut Eval<'_>,
        span: Span,
        generic: bool,
        mut admit: impl FnMut(Option<(usize, &V, &Type, Span)>, &Eval<'_>) -> R<()>,
    ) -> R<Self> {
        let mut current = plan;
        for ordinal in 0..=STAGES {
            let node = current.node();
            match &node.kind {
                Kind::Sequence(_)
                | Kind::Range { .. }
                | Kind::Repeat(_)
                | Kind::Iterate { .. }
                | Kind::Unfold { .. }
                    if generic
                        || !matches!(node.kind, Kind::Iterate { .. } | Kind::Unfold { .. }) =>
                {
                    match &node.kind {
                        Kind::Iterate {
                            callback,
                            signature,
                            ..
                        }
                        | Kind::Unfold {
                            callback,
                            signature,
                            ..
                        } => admit(Some((ordinal, callback, signature, node.span)), eval)?,
                        _ => {}
                    }
                    // The terminal knows it saw the complete live extent
                    // before the cursor allocates or pulls its first item.
                    admit(None, eval)?;
                    return Ok(Self {
                        reader: Cursor::open(plan, eval, span)?,
                        values: TrackedVec::new(),
                        span,
                    });
                }
                Kind::Then { from, step } => {
                    match step {
                        Step::Map {
                            callback,
                            signature,
                        }
                        | Step::Filter {
                            callback,
                            signature,
                        }
                        | Step::TakeWhile {
                            callback,
                            signature,
                        } => admit(Some((ordinal, callback, signature, node.span)), eval)?,
                        Step::Take(_) | Step::Drop(_) => {}
                        Step::Scan(scan) if generic => admit(
                            Some((ordinal, &scan.callback, &scan.signature, node.span)),
                            eval,
                        )?,
                        Step::Batch(_) | Step::Window(_) if generic => {}
                        Step::Scan(_) | Step::Batch(_) | Step::Window(_) => {
                            return Err(invariant(node.span, "non-owned stream stage"))
                        }
                    }
                    current = from;
                }
                // These source protocols still contain synchronous authored
                // calls or require graph-return custody. Refuse explicitly
                // before cursor allocation/pulls; earlier effects may exist.
                _ => {
                    return Err(invariant(
                        node.span,
                        "stream source continuation is not VM-owned",
                    ))
                }
            }
        }
        Err(invariant(
            span,
            "owned stream exceeds its checked stage extent",
        ))
    }

    pub(in crate::hir_eval) fn step(self, eval: &mut Eval<'_>) -> R<CollectStep> {
        self.advance(eval, PullInput::default())
    }

    fn advance(mut self, eval: &mut Eval<'_>, mut input: PullInput) -> R<CollectStep> {
        loop {
            match self.reader.drive(eval, input)? {
                PullStep::Ready(Pull::Item(item)) => {
                    eval.record_owned_stream_pull();
                    push_collect(&mut self.values, item, self.span)?;
                    input = PullInput::default();
                }
                PullStep::Ready(Pull::End) => {
                    return Ok(CollectStep::Done(V::Sequence(SharedValues::from_tracked(
                        self.values,
                    ))));
                }
                PullStep::Ready(Pull::Source) => {
                    return Err(invariant(
                        self.span,
                        "owned stream requested a graph source",
                    ))
                }
                PullStep::Callback(StageDemand { arguments, resume }) => {
                    // Owned collect excludes general source delivery before
                    // opening its cursor. Reuse this unreachable payload's
                    // space in the native envelope for closed stage tickets.
                    if resume.delivered.is_some() {
                        return Err(invariant(
                            self.span,
                            "owned stream requested source delivery",
                        ));
                    }
                    return Ok(CollectStep::Call {
                        arguments,
                        pending: PendingCollect {
                            cursor: self,
                            resume: resume.with_delivery(()),
                        },
                    });
                }
            }
        }
    }
}

impl PendingCollect {
    /// Reuse the scan return token's otherwise empty retained-item slot.
    /// This preserves the original tracked return-envelope size and charge.
    pub(in crate::hir_eval) fn hold_scan_item(&mut self, item: V) -> R<()> {
        let node = self.resume.owner.node();
        if !matches!(
            node.kind,
            Kind::Then {
                step: Step::Scan(_),
                ..
            }
        ) || self.resume.kept.is_some()
        {
            return Err(invariant(node.span, "invalid stream scan prefix custody"));
        }
        self.resume.kept = Some(item);
        Ok(())
    }

    pub(in crate::hir_eval) fn take_scan_item(&mut self) -> Option<V> {
        matches!(
            self.resume.owner.node().kind,
            Kind::Then {
                step: Step::Scan(_),
                ..
            }
        )
        .then(|| self.resume.kept.take())
        .flatten()
    }

    /// Same outer-to-inner ordinal as preflight; prove the pending stage
    /// still belongs to this exact, unmodified cursor before using a ticket.
    pub(in crate::hir_eval) fn verified_stage(&self) -> R<(usize, Span)> {
        let stages = &self.cursor.reader.stages;
        let index = self.resume.index;
        if stages
            .get(index)
            .is_none_or(|stage| !Rc::ptr_eq(&stage.plan, &self.resume.owner))
        {
            return Err(invariant(
                self.resume.owner.node().span,
                "stream callback reaches a foreign stage",
            ));
        }
        Ok((stages.len() - 1 - index, self.resume.owner.node().span))
    }

    pub(in crate::hir_eval) fn callback(&self) -> R<(&V, &Type, Span)> {
        let (callback, signature) = self.resume.callback()?;
        Ok((callback, signature, self.resume.owner.node().span))
    }

    pub(in crate::hir_eval) fn accept(mut self, eval: &mut Eval<'_>, result: V) -> R<CollectStep> {
        let input = self
            .resume
            .with_delivery(None)
            .accept(&mut self.cursor.reader, result)?;
        self.cursor.advance(eval, input)
    }
}

fn push_collect(values: &mut TrackedVec<V>, item: V, span: Span) -> R<()> {
    if values.len() == resources::limits().max_elements {
        return Err(error(span, "stream collection element limit exceeded"));
    }
    values.try_push(item).map_err(|why| error(span, why))
}

impl ScanSpec {
    fn advance(&self, eval: &mut Eval<'_>, acc: V, item: V, span: Span) -> R<V> {
        let Type::Fun(seed, next) = &self.signature else {
            return Err(invariant(span, "stream scan lacks a checked signature"));
        };
        let Type::Fun(input, output) = next.as_ref() else {
            return Err(invariant(span, "stream scan lacks a checked accumulator"));
        };
        eval.stream_frame_scope(output, |eval| {
            eval.apply_dyadic(&self.callback, (acc, seed), (item, input), output, span)
        })
    }
}

fn freeze(values: &mut TrackedVec<V>) -> V {
    V::Sequence(SharedValues::from_tracked(mem::replace(
        values,
        TrackedVec::new(),
    )))
}

fn unary(eval: &mut Eval<'_>, callback: &V, signature: &Type, value: V, span: Span) -> R<V> {
    let Type::Fun(input, output) = signature else {
        return Err(invariant(span, "stream callback lacks a checked signature"));
    };
    #[cfg(feature = "backend-audit")]
    let _phase = eval.trace_phase(
        crate::hir_eval::engine::ReferencePhase::CallbackExecution,
        "stream.unary",
        "stream_cursor",
    );
    eval.apply_unary(
        callback.clone(),
        value,
        input.as_ref().clone(),
        output.as_ref().clone(),
        span,
    )
}

pub(super) fn apply(
    op: CoreOp,
    args: Vec<V>,
    inputs: &[Type],
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    let natural = |value: &V| exact_index(value).map_err(|why| error(span, why));
    match (op, args.as_slice()) {
        (StreamFrom, [V::Sequence(values)]) => {
            values.track().map_err(|why| error(span, why))?;
            Plan::make(PlanShape::LEAF, None, span, || {
                Kind::Sequence(values.clone())
            })
        }
        (StreamRange, [first, count]) => {
            let count = natural(count)?;
            Plan::make(PlanShape::LEAF, None, span, || Kind::Range {
                first: first.clone(),
                count,
            })
        }
        (StreamUnfold, [seed, callback]) => {
            Plan::make(PlanShape::LEAF, Some(&inputs[1]), span, || Kind::Unfold {
                seed: seed.clone(),
                callback: callback.clone(),
                signature: inputs[1].clone(),
            })
        }
        (StreamIterate, [callback, seed]) => {
            Plan::make(PlanShape::LEAF, Some(&inputs[0]), span, || Kind::Iterate {
                seed: seed.clone(),
                callback: callback.clone(),
                signature: inputs[0].clone(),
            })
        }
        (StreamRepeat, [item]) => {
            Plan::make(PlanShape::LEAF, None, span, || Kind::Repeat(item.clone()))
        }
        (StreamFlatMap, [callback, V::Stream(from)]) => {
            Plan::make(from.node().shape.flat_map(), Some(&inputs[0]), span, || {
                Kind::FlatMap {
                    from: from.clone(),
                    callback: callback.clone(),
                    signature: inputs[0].clone(),
                }
            })
        }
        (StreamMap | StreamFilter | StreamTakeWhile, [callback, V::Stream(from)]) => {
            Plan::make(from.node().shape.then(), Some(&inputs[0]), span, || {
                let signature = inputs[0].clone();
                let callback = callback.clone();
                let step = match op {
                    StreamMap => Step::Map {
                        callback,
                        signature,
                    },
                    StreamFilter => Step::Filter {
                        callback,
                        signature,
                    },
                    StreamTakeWhile => Step::TakeWhile {
                        callback,
                        signature,
                    },
                    _ => unreachable!("checked stream callback operation"),
                };
                Kind::Then {
                    from: from.clone(),
                    step,
                }
            })
        }
        (StreamTake | StreamDrop | StreamBatch | StreamWindow, [count, V::Stream(from)]) => {
            let count = natural(count)?;
            let step = match op {
                StreamTake => Step::Take(count),
                StreamDrop => Step::Drop(count),
                StreamBatch => {
                    if count == 0 || count > resources::limits().max_elements {
                        return Err(error(
                            span,
                            "stream batch size must be within the collection element limit",
                        ));
                    }
                    Step::Batch(count)
                }
                StreamWindow => {
                    if count == 0 || count > resources::limits().max_elements {
                        return Err(error(
                            span,
                            "stream window width must be positive and within the collection element limit",
                        ));
                    }
                    Step::Window(count)
                }
                _ => unreachable!("checked stream count operation"),
            };
            Plan::make(from.node().shape.then(), None, span, || Kind::Then {
                from: from.clone(),
                step,
            })
        }
        (StreamWindowMap | StreamBatchMap, [width, callback, plan @ V::Stream(_)]) => {
            // Operands have already been evaluated strictly in written order.
            // Construct and charge the same two lazy stages as the named form.
            let windows = apply(
                if op == StreamWindowMap {
                    StreamWindow
                } else {
                    StreamBatch
                },
                vec![width.clone(), plan.clone()],
                &[],
                eval,
                span,
            )?;
            apply(
                StreamMap,
                vec![callback.clone(), windows],
                &inputs[1..2],
                eval,
                span,
            )
        }
        (StreamScan, [callback, seed, V::Stream(from)]) => Plan::make_with_extra(
            from.node().shape.then(),
            Some(&inputs[0]),
            mem::size_of::<ScanSpec>(),
            span,
            || Kind::Then {
                from: from.clone(),
                step: Step::Scan(Box::new(ScanSpec {
                    seed: seed.clone(),
                    callback: callback.clone(),
                    signature: inputs[0].clone(),
                })),
            },
        ),
        (StreamZip | StreamConcat | StreamInterleave, [V::Stream(left), V::Stream(right)]) => {
            let policy = match op {
                StreamZip => MergePolicy::Zip,
                StreamConcat => MergePolicy::Concat,
                StreamInterleave => MergePolicy::Interleave,
                _ => unreachable!("checked binary stream source"),
            };
            Plan::make(
                PlanShape::merge(left.node().shape, right.node().shape),
                None,
                span,
                || Kind::Merge(Merge::new(policy, left.clone(), right.clone())),
            )
        }
        (StreamFold | StreamFoldWith, [_, _, V::Stream(plan)]) => {
            let seed_position = op.stream_fold_seed().expect("fold operand roles");
            let (seed, callback) = (&args[seed_position], &args[1 - seed_position]);
            let [_, _, stream] = inputs else {
                return Err(invariant(span, "stream fold lacks checked operands"));
            };
            let accumulator = &inputs[seed_position];
            let input = stream
                .stream_element()
                .ok_or_else(|| invariant(span, "stream fold lacks checked element type"))?;
            let mut cursor = Reader::open(plan, eval, span)?;
            let mut value = seed.clone();
            while let Some(item) = cursor.next(eval)? {
                value = eval.stream_frame_scope(accumulator, |eval| {
                    eval.apply_dyadic(
                        callback,
                        (value, accumulator),
                        (item, input),
                        accumulator,
                        span,
                    )
                })?;
            }
            Ok(value)
        }
        (StreamCollect, [V::Stream(plan)]) => {
            let mut cursor = Reader::open(plan, eval, span)?;
            let mut values = TrackedVec::new();
            while let Some(item) = cursor.next(eval)? {
                push_collect(&mut values, item, span)?;
            }
            Ok(V::Sequence(SharedValues::from_tracked(values)))
        }
        _ => Err(invariant(span, "invalid checked stream operands")),
    }
}
