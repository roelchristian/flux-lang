//! Explicit, demand-driven traversal of a bounded stream source graph.
use super::{
    error, invariant, unary, Cursor, Eval, Kind, Plan, Pull, PullInput, PullStep, Rc, SharedValues,
    Span, StageDemand, StageReturn, TrackedVec, PLAN_NODES, R, STAGES, V,
};

use super::{push_collect, resources::MemoryReservation, CollectArguments, Step};
use crate::{
    hir::{ExprId, HirProgram},
    types::Type,
};
use std::ops::ControlFlow;

#[derive(Clone, Copy)]
pub(super) enum MergePolicy {
    Zip,
    Concat,
    Interleave,
}

pub(super) struct Merge {
    policy: MergePolicy,
    children: [Rc<Plan>; 2],
}

impl Merge {
    pub(super) fn new(policy: MergePolicy, left: Rc<Plan>, right: Rc<Plan>) -> Self {
        Self {
            policy,
            children: [left, right],
        }
    }
}

pub(super) enum Reader {
    Linear(Cursor),
    Graph(Graph),
}

impl Reader {
    pub(super) fn open(plan: &Rc<Plan>, eval: &mut Eval<'_>, span: Span) -> R<Self> {
        let cursor = Cursor::open(plan, eval, span)?;
        Ok(if plan.node().shape.depth == plan.node().shape.chain {
            Self::Linear(cursor)
        } else {
            Self::Graph(Graph::open(cursor, span)?)
        })
    }

    pub(super) fn next(&mut self, eval: &mut Eval<'_>) -> R<Option<V>> {
        match self {
            Self::Linear(cursor) => match cursor.pull(eval, None)? {
                Pull::Item(value) => Ok(Some(value)),
                Pull::End => Ok(None),
                Pull::Source => unreachable!("linear stream has a simple source"),
            },
            Self::Graph(graph) => graph.next(eval),
        }
    }
}

#[derive(Clone, Copy)]
enum Child {
    Unopened,
    Open(usize),
    End,
}

struct Branch {
    // Child states are independent even when both branches share a plan.
    children: [Child; 2],
    turn: usize,
    zipped_left: Option<V>,
}

impl Branch {
    fn side(&self, policy: MergePolicy) -> Option<usize> {
        let left = !matches!(self.children[0], Child::End);
        let right = !matches!(self.children[1], Child::End);
        match policy {
            MergePolicy::Zip => (left && right).then_some(usize::from(self.zipped_left.is_some())),
            MergePolicy::Concat => left.then_some(0).or(right.then_some(1)),
            MergePolicy::Interleave => match (left, right) {
                (true, true) => Some(self.turn),
                (true, false) => Some(0),
                (false, true) => Some(1),
                (false, false) => None,
            },
        }
    }

    fn received(
        &mut self,
        policy: MergePolicy,
        side: usize,
        item: Option<V>,
        span: Span,
    ) -> R<Signal> {
        Ok(match (policy, side, item) {
            (MergePolicy::Zip, 0, Some(left)) => {
                self.zipped_left = Some(left);
                Signal::Source
            }
            (MergePolicy::Zip, 1, Some(right)) => {
                let left = self.zipped_left.take().expect("zip requested left first");
                let tuple = SharedValues::try_collect(2, span, [Ok(left), Ok(right)])?;
                Signal::delivered(Some(Some(V::Tuple(tuple))))
            }
            (MergePolicy::Zip, _, None) => {
                self.zipped_left = None;
                Signal::delivered(Some(None))
            }
            (MergePolicy::Interleave, side, Some(value)) => {
                self.turn = 1 - side;
                Signal::delivered(Some(Some(value)))
            }
            (_, _, Some(value)) => Signal::delivered(Some(Some(value))),
            (_, _, None) => Signal::Source,
        })
    }
}

struct Row {
    cursor: Cursor,
    branch: Option<Branch>,
    // Logical transformations and composition edges above this row, not
    // just the count of branch returns on the current graph route.
    prefix_edges: usize,
}

impl Row {
    fn new(cursor: Cursor, prefix_edges: usize) -> Self {
        let branch = matches!(
            &cursor.source.node().kind,
            Kind::Merge(_) | Kind::FlatMap { .. }
        )
        .then_some(Branch {
            children: [Child::Unopened; 2],
            turn: 0,
            zipped_left: None,
        });
        Self {
            cursor,
            branch,
            prefix_edges,
        }
    }

    fn child_prefix(&self) -> usize {
        self.prefix_edges + self.cursor.stages.len() + 1
    }

    fn source(&self) -> (&Kind, Span) {
        let root = self.cursor.source.node();
        (&root.kind, root.span)
    }
}

enum Slot {
    Free(Option<usize>),
    Live(Row),
}

struct ReturnTo {
    row: usize,
    side: usize,
}

/// A yielded generator owns its exact immutable source and outer item.
struct GeneratorDemand {
    owner: Rc<Plan>,
    argument: V,
}

fn generator_callback(owner: &Plan) -> R<(&V, &Type, Span)> {
    let node = owner.node();
    let Kind::FlatMap {
        callback,
        signature,
        ..
    } = &node.kind
    else {
        return Err(invariant(node.span, "invalid stream generator owner"));
    };
    Ok((callback, signature, node.span))
}

enum Signal {
    // None means the row has not asked upstream for input; Some(None)
    // delivers EOF and allows existing downstream buffers to flush.
    Drive(PullInput),
    Source,
    Return(Option<V>),
}

impl Signal {
    fn delivered(value: Option<Option<V>>) -> Self {
        Self::Drive(PullInput {
            delivered: value,
            item: None,
        })
    }
}

enum GraphStep {
    Done(Option<V>),
    Call { row: usize, demand: StageDemand },
    Generate { row: usize, demand: GeneratorDemand },
}

pub(super) struct Graph {
    rows: TrackedVec<Slot>,
    route: TrackedVec<ReturnTo>,
    free: Option<usize>,
}

impl Graph {
    fn open(cursor: Cursor, span: Span) -> R<Self> {
        let mut this = Self {
            rows: TrackedVec::new(),
            route: TrackedVec::new(),
            free: None,
        };
        this.push(Row::new(cursor, 0), span)?;
        Ok(this)
    }

    fn push(&mut self, row: Row, span: Span) -> R<usize> {
        if let Some(id) = self.free {
            let Slot::Free(next) = self.rows[id] else {
                unreachable!("checked free row")
            };
            self.free = next;
            self.rows[id] = Slot::Live(row);
            return Ok(id);
        }
        let id = self.rows.len();
        self.rows
            .try_push_bounded(Slot::Live(row), PLAN_NODES)
            .map_err(|why| error(span, why))?;
        Ok(id)
    }

    fn row(&self, id: usize) -> &Row {
        let Slot::Live(row) = &self.rows[id] else {
            unreachable!("checked live row")
        };
        row
    }

    fn row_mut(&mut self, id: usize) -> &mut Row {
        let Slot::Live(row) = &mut self.rows[id] else {
            unreachable!("checked live row")
        };
        row
    }

    // EOF can also mean a child stopped at a downstream take, so retire
    // that child's still-live descendants without spending additional fuel
    // or allocating during resource cleanup. Both source forms have at most
    // two live children within the checked static and dynamic depth limit.
    fn retire(&mut self, id: usize) {
        let mut pending = [0; STAGES + 2];
        pending[0] = id;
        let mut len = 1;
        while len != 0 {
            len -= 1;
            let id = pending[len];
            let Slot::Live(row) = std::mem::replace(&mut self.rows[id], Slot::Free(self.free))
            else {
                unreachable!("checked source ownership")
            };
            self.free = Some(id);
            if let Some(branch) = row.branch {
                for child in branch.children {
                    if let Child::Open(child) = child {
                        pending[len] = child;
                        len += 1;
                    }
                }
            }
        }
    }

    fn close_source(&mut self, id: usize) {
        let Some(branch) = self.row_mut(id).branch.as_mut() else {
            return;
        };
        branch.zipped_left = None;
        for child in std::mem::replace(&mut branch.children, [Child::End; 2]) {
            if let Child::Open(child) = child {
                self.retire(child);
            }
        }
    }

    fn open_generator(
        &mut self,
        row: usize,
        plan: Rc<Plan>,
        eval: &mut Eval<'_>,
        span: Span,
        verify: impl FnOnce(&Plan, &Eval<'_>) -> R<()>,
    ) -> R<()> {
        let prefix = self.row(row).child_prefix();
        if prefix + usize::from(plan.node().shape.depth) > STAGES {
            return Err(error(
                span,
                "stream plan stage limit exceeded by a dependent generator",
            ));
        }
        verify(&plan, eval)?;
        let cursor = Cursor::open(&plan, eval, span)?;
        let inner = self.push(Row::new(cursor, prefix), span)?;
        self.row_mut(row)
            .branch
            .as_mut()
            .expect("checked source cursor")
            .children[1] = Child::Open(inner);
        Ok(())
    }

    fn next(&mut self, eval: &mut Eval<'_>) -> R<Option<V>> {
        let mut step = self.drive(0, Signal::delivered(None), eval)?;
        loop {
            match step {
                GraphStep::Done(value) => return Ok(value),
                GraphStep::Call { row, demand } => {
                    let (resume, value) = demand.run(eval)?;
                    step = self.accept(row, resume, eval, value)?;
                }
                GraphStep::Generate { row, demand } => {
                    let (callback, signature, span) = generator_callback(&demand.owner)?;
                    let value = unary(eval, callback, signature, demand.argument, span)?;
                    step = self.accept_generator(row, demand.owner, eval, value, |_, _| Ok(()))?;
                }
            }
        }
    }

    fn require_active(&self, row: usize, span: Span) -> R<()> {
        let active = self.route.last().map_or(0, |parent| {
            match self
                .row(parent.row)
                .branch
                .as_ref()
                .map(|branch| branch.children[parent.side])
            {
                Some(Child::Open(child)) => child,
                _ => usize::MAX,
            }
        });
        if active != row || !matches!(self.rows.get(row), Some(Slot::Live(_))) {
            return Err(invariant(
                span,
                "stream callback returns to a foreign graph route",
            ));
        }
        Ok(())
    }

    fn accept(
        &mut self,
        row: usize,
        resume: StageReturn,
        eval: &mut Eval<'_>,
        value: V,
    ) -> R<GraphStep> {
        self.require_active(row, resume.owner.node().span)?;
        let input = resume.accept(&mut self.row_mut(row).cursor, value)?;
        self.drive(row, Signal::Drive(input), eval)
    }

    fn accept_generator(
        &mut self,
        row: usize,
        owner: Rc<Plan>,
        eval: &mut Eval<'_>,
        value: V,
        verify: impl FnOnce(&Plan, &Eval<'_>) -> R<()>,
    ) -> R<GraphStep> {
        let (_, _, span) = generator_callback(&owner)?;
        self.require_active(row, span)?;
        let active = self.row(row);
        if !Rc::ptr_eq(&active.cursor.source, &owner)
            || !matches!(
                active.branch.as_ref().map(|branch| branch.children),
                Some([Child::Open(_), Child::Unopened | Child::End])
            )
        {
            return Err(invariant(
                span,
                "stream generator returns to a foreign source",
            ));
        }
        let V::Stream(plan) = value else {
            return Err(invariant(span, "stream generator returned a non-stream"));
        };
        self.open_generator(row, plan, eval, span, verify)?;
        self.drive(row, Signal::Source, eval)
    }

    fn drive(&mut self, mut id: usize, mut signal: Signal, eval: &mut Eval<'_>) -> R<GraphStep> {
        loop {
            signal = match signal {
                Signal::Drive(input) => {
                    let cursor = &mut self.row_mut(id).cursor;
                    let next = match cursor.drive(eval, input)? {
                        PullStep::Ready(ready) => ready,
                        PullStep::Callback(demand) => {
                            return Ok(GraphStep::Call { row: id, demand })
                        }
                    };
                    if cursor.closed_before.is_some() {
                        self.close_source(id);
                    }
                    match next {
                        Pull::Source => Signal::Source,
                        Pull::Item(value) => Signal::Return(Some(value)),
                        Pull::End => Signal::Return(None),
                    }
                }
                Signal::Source => {
                    let row = self.row(id);
                    let (source, span) = row.source();
                    let branch = row.branch.as_ref().expect("checked source cursor");
                    let side = match source {
                        Kind::Merge(merge) => branch.side(merge.policy),
                        Kind::FlatMap { .. } => {
                            if matches!(branch.children[1], Child::Open(_)) {
                                Some(1)
                            } else if matches!(branch.children[0], Child::End) {
                                None
                            } else {
                                Some(0)
                            }
                        }
                        _ => unreachable!("checked branching source"),
                    };
                    let Some(side) = side else {
                        signal = Signal::delivered(Some(None));
                        continue;
                    };
                    eval.tick(span)?;
                    let child = match branch.children[side] {
                        Child::Unopened => {
                            let plan = match source {
                                Kind::Merge(merge) => merge.children[side].clone(),
                                Kind::FlatMap { from, .. } if side == 0 => from.clone(),
                                _ => return Err(invariant(span, "missing stream generator plan")),
                            };
                            let prefix = row.child_prefix();
                            let cursor = Cursor::open(&plan, eval, span)?;
                            let child = self.push(Row::new(cursor, prefix), span)?;
                            self.row_mut(id)
                                .branch
                                .as_mut()
                                .expect("checked source cursor")
                                .children[side] = Child::Open(child);
                            child
                        }
                        Child::Open(child) => child,
                        Child::End => {
                            return Err(invariant(span, "exhausted stream child requested"))
                        }
                    };
                    self.route
                        .try_push(ReturnTo { row: id, side })
                        .map_err(|why| error(span, why))?;
                    id = child;
                    Signal::delivered(None)
                }
                Signal::Return(value) => {
                    let Some(parent) = self.route.pop() else {
                        return Ok(GraphStep::Done(value));
                    };
                    let child = id;
                    id = parent.row;
                    let (source, span) = self.row(id).source();
                    let (policy, value) = match (source, parent.side, value) {
                        (Kind::Merge(merge), _, value) => (Some(merge.policy), value),
                        (Kind::FlatMap { .. }, 0, Some(value)) => {
                            // A pull never starts a later outer generator while
                            // the current inner cursor can still yield values.
                            let demand = GeneratorDemand {
                                owner: self.row(id).cursor.source.clone(),
                                argument: value,
                            };
                            return Ok(GraphStep::Generate { row: id, demand });
                        }
                        (Kind::FlatMap { .. }, _, value) => (None, value),
                        _ => unreachable!("checked branching source"),
                    };
                    if value.is_none() {
                        self.retire(child);
                    }
                    let branch = self
                        .row_mut(id)
                        .branch
                        .as_mut()
                        .expect("checked source cursor");
                    if value.is_none() {
                        branch.children[parent.side] = Child::End;
                    }
                    let next = match policy {
                        Some(policy) => branch.received(policy, parent.side, value, span)?,
                        None => match value {
                            Some(value) => Signal::delivered(Some(Some(value))),
                            None => Signal::Source,
                        },
                    };
                    if matches!(
                        next,
                        Signal::Drive(PullInput {
                            delivered: Some(None),
                            ..
                        })
                    ) {
                        self.close_source(id);
                    }
                    next
                }
            }
        }
    }
}

/// The authored plan shape bounds both depth and occurrences, even when the
/// two sides share a node. Preflight walks metadata without opening cursors.
fn walk_plan<B>(
    plan: &Plan,
    mut visit: impl FnMut(&super::Node) -> ControlFlow<B>,
) -> ControlFlow<B> {
    let mut pending = [None; STAGES + 1];
    pending[0] = Some(plan);
    let mut len = 1;
    while len > 0 {
        len -= 1;
        let node = pending[len]
            .take()
            .expect("checked stream plan visit")
            .node();
        visit(node)?;
        match &node.kind {
            Kind::Merge(merge) => {
                pending[len] = Some(&merge.children[1]);
                pending[len + 1] = Some(&merge.children[0]);
                len += 2;
            }
            Kind::Then { from, .. } | Kind::FlatMap { from, .. } => {
                pending[len] = Some(from);
                len += 1;
            }
            _ => {}
        }
    }
    ControlFlow::Continue(())
}

pub(in crate::hir_eval) struct GraphDemand {
    reader: Reader,
    terminal: Terminal,
    span: Span,
}

pub(in crate::hir_eval) enum GraphDemandStep {
    Done(V),
    Call {
        arguments: CollectArguments,
        pending: GraphDemandPending,
    },
}

pub(in crate::hir_eval) enum FoldSignature {
    /// A closed source type can be borrowed across the whole demand.
    Source(ExprId),
    Applied {
        ty: Type,
        _memory: MemoryReservation,
        _tuple: Option<SharedValues<V>>,
    },
}

impl FoldSignature {
    fn ty<'a>(&'a self, program: &'a HirProgram) -> &'a Type {
        match self {
            Self::Source(operand) => &program.node(*operand).ty,
            Self::Applied { ty, .. } => ty,
        }
    }
}

enum Terminal {
    Collect(TrackedVec<V>),
    Fold {
        callback: V,
        signature: FoldSignature,
        accumulator: Option<V>,
    },
}

enum GraphReturn {
    Stage { row: usize, resume: StageReturn },
    Generator { row: usize, owner: Rc<Plan> },
    Fold,
}

pub(in crate::hir_eval) struct GraphDemandPending {
    demand: GraphDemand,
    resume: GraphReturn,
}

fn check_plan(
    plan: &Plan,
    eval: &Eval<'_>,
    mut check: impl FnMut(&V, &Type, Span, &Eval<'_>) -> R<()>,
) -> R<()> {
    let proof = walk_plan(plan, |node| {
        let result = match &node.kind {
            Kind::Then { step, .. } => match step {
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
                } => check(callback, signature, node.span, eval),
                Step::Scan(scan) => check(&scan.callback, &scan.signature, node.span, eval),
                _ => Ok(()),
            },
            Kind::Iterate {
                callback,
                signature,
                ..
            }
            | Kind::Unfold {
                callback,
                signature,
                ..
            } => check(callback, signature, node.span, eval),
            Kind::FlatMap {
                callback,
                signature,
                ..
            } => check(callback, signature, node.span, eval),
            _ => Ok(()),
        };
        match result {
            Ok(()) => ControlFlow::Continue(()),
            Err(error) => ControlFlow::Break(error),
        }
    });
    if let ControlFlow::Break(error) = proof {
        return Err(error);
    }
    Ok(())
}

impl GraphDemand {
    pub(in crate::hir_eval) fn open(
        plan: &Rc<Plan>,
        eval: &mut Eval<'_>,
        span: Span,
        check: impl FnMut(&V, &Type, Span, &Eval<'_>) -> R<()>,
    ) -> R<Self> {
        Self::open_terminal(
            plan,
            Terminal::Collect(TrackedVec::new()),
            eval,
            span,
            check,
        )
    }

    pub(in crate::hir_eval) fn fold(
        plan: &Rc<Plan>,
        callback: V,
        signature: FoldSignature,
        seed: V,
        eval: &mut Eval<'_>,
        span: Span,
        mut check: impl FnMut(&V, &Type, Span, &Eval<'_>) -> R<()>,
    ) -> R<Self> {
        check(&callback, signature.ty(eval.p), span, eval)?;
        Self::open_terminal(
            plan,
            Terminal::Fold {
                callback,
                signature,
                accumulator: Some(seed),
            },
            eval,
            span,
            check,
        )
    }

    fn open_terminal(
        plan: &Rc<Plan>,
        terminal: Terminal,
        eval: &mut Eval<'_>,
        span: Span,
        check: impl FnMut(&V, &Type, Span, &Eval<'_>) -> R<()>,
    ) -> R<Self> {
        check_plan(plan, eval, check)?;
        Ok(Self {
            reader: Reader::open(plan, eval, span)?,
            terminal,
            span,
        })
    }

    pub(in crate::hir_eval) fn step(mut self, eval: &mut Eval<'_>) -> R<GraphDemandStep> {
        let step = self.next(eval)?;
        self.advance(step, eval)
    }

    fn next(&mut self, eval: &mut Eval<'_>) -> R<GraphStep> {
        match &mut self.reader {
            Reader::Linear(cursor) => Self::linear(cursor, eval, PullInput::default(), self.span),
            Reader::Graph(graph) => graph.drive(0, Signal::delivered(None), eval),
        }
    }

    fn linear(
        cursor: &mut Cursor,
        eval: &mut Eval<'_>,
        input: PullInput,
        span: Span,
    ) -> R<GraphStep> {
        Ok(match cursor.drive(eval, input)? {
            PullStep::Ready(Pull::Item(item)) => GraphStep::Done(Some(item)),
            PullStep::Ready(Pull::End) => GraphStep::Done(None),
            PullStep::Callback(demand) => GraphStep::Call { row: 0, demand },
            PullStep::Ready(Pull::Source) => {
                return Err(invariant(span, "linear stream requested a graph source"));
            }
        })
    }

    fn advance(mut self, mut step: GraphStep, eval: &mut Eval<'_>) -> R<GraphDemandStep> {
        loop {
            let (arguments, resume) = match step {
                GraphStep::Done(Some(item)) => {
                    eval.record_owned_stream_pull();
                    match &mut self.terminal {
                        Terminal::Collect(values) => {
                            push_collect(values, item, self.span)?;
                            step = self.next(eval)?;
                            continue;
                        }
                        Terminal::Fold { accumulator, .. } => {
                            let seed = accumulator.take().ok_or_else(|| {
                                invariant(self.span, "stream fold lost its accumulator")
                            })?;
                            (CollectArguments::Dyadic([seed, item]), GraphReturn::Fold)
                        }
                    }
                }
                GraphStep::Done(None) => {
                    let value = match self.terminal {
                        Terminal::Collect(values) => {
                            V::Sequence(SharedValues::from_tracked(values))
                        }
                        Terminal::Fold {
                            signature,
                            accumulator,
                            ..
                        } => {
                            let value = accumulator.ok_or_else(|| {
                                invariant(self.span, "stream fold lost its result")
                            })?;
                            if matches!(signature, FoldSignature::Applied { .. }) {
                                crate::hir_eval::wide::guard_embedded(value)
                                    .map_err(|why| error(self.span, why))?
                            } else {
                                value
                            }
                        }
                    };
                    return Ok(GraphDemandStep::Done(value));
                }
                GraphStep::Generate { row, demand } => (
                    CollectArguments::Unary(demand.argument),
                    GraphReturn::Generator {
                        row,
                        owner: demand.owner,
                    },
                ),
                GraphStep::Call { row, demand } => (
                    demand.arguments,
                    GraphReturn::Stage {
                        row,
                        resume: demand.resume,
                    },
                ),
            };
            return Ok(GraphDemandStep::Call {
                arguments,
                pending: GraphDemandPending {
                    demand: self,
                    resume,
                },
            });
        }
    }
}

impl GraphDemandPending {
    pub(in crate::hir_eval) fn callback<'a>(
        &'a self,
        program: &'a HirProgram,
    ) -> R<(&'a V, &'a Type, Span)> {
        match &self.resume {
            GraphReturn::Stage { resume, .. } => {
                let (callback, signature) = resume.callback()?;
                Ok((callback, signature, resume.owner.node().span))
            }
            GraphReturn::Generator { owner, .. } => generator_callback(owner),
            GraphReturn::Fold => match &self.demand.terminal {
                Terminal::Fold {
                    callback,
                    signature,
                    ..
                } => Ok((callback, signature.ty(program), self.demand.span)),
                Terminal::Collect(_) => {
                    Err(invariant(self.demand.span, "unexpected fold callback"))
                }
            },
        }
    }

    pub(in crate::hir_eval) fn accept(
        mut self,
        eval: &mut Eval<'_>,
        value: V,
        check: impl FnMut(&V, &Type, Span, &Eval<'_>) -> R<()>,
    ) -> R<GraphDemandStep> {
        let span = self.demand.span;
        let step = match self.resume {
            GraphReturn::Stage { row, resume } => match &mut self.demand.reader {
                Reader::Linear(cursor) => {
                    let input = resume.accept(cursor, value)?;
                    GraphDemand::linear(cursor, eval, input, span)?
                }
                Reader::Graph(graph) => graph.accept(row, resume, eval, value)?,
            },
            GraphReturn::Generator { row, owner } => {
                let Reader::Graph(graph) = &mut self.demand.reader else {
                    return Err(invariant(span, "linear stream returned a generator"));
                };
                graph.accept_generator(row, owner, eval, value, |plan, eval| {
                    check_plan(plan, eval, check)
                })?
            }
            GraphReturn::Fold => {
                let Terminal::Fold {
                    accumulator: slot @ None,
                    ..
                } = &mut self.demand.terminal
                else {
                    return Err(invariant(span, "stream fold has no pending accumulator"));
                };
                *slot = Some(value);
                self.demand.next(eval)?
            }
        };
        self.demand.advance(step, eval)
    }
}
