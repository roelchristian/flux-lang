//! Explicit, demand-driven traversal of a bounded stream source graph.
use super::{
    error, invariant, Cursor, Eval, Kind, Plan, Pull, Rc, SharedValues, Span, TrackedVec, R,
    STAGES, V,
};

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
                Signal::Drive(Some(Some(V::Tuple(tuple))))
            }
            (MergePolicy::Zip, _, None) => {
                self.zipped_left = None;
                Signal::Drive(Some(None))
            }
            (MergePolicy::Interleave, side, Some(value)) => {
                self.turn = 1 - side;
                Signal::Drive(Some(Some(value)))
            }
            (_, _, Some(value)) => Signal::Drive(Some(Some(value))),
            (_, _, None) => Signal::Source,
        })
    }
}

struct Row {
    cursor: Cursor,
    branch: Option<Branch>,
}

impl Row {
    fn new(cursor: Cursor) -> Self {
        let branch = matches!(&cursor.source.node().kind, Kind::Merge(_)).then_some(Branch {
            children: [Child::Unopened; 2],
            turn: 0,
            zipped_left: None,
        });
        Self { cursor, branch }
    }

    fn merge(&self) -> (&Merge, Span) {
        let root = self.cursor.source.node();
        let Kind::Merge(merge) = &root.kind else {
            unreachable!("checked binary source")
        };
        (merge, root.span)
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

enum Signal {
    // None means the row has not asked upstream for input; Some(None)
    // delivers EOF and allows existing downstream buffers to flush.
    Drive(Option<Option<V>>),
    Source,
    Return(Option<V>),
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
        this.push(Row::new(cursor), span)?;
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
            .try_push(Slot::Live(row))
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
    // or allocating during resource cleanup. Only binary paths are stacked.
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

    fn next(&mut self, eval: &mut Eval<'_>) -> R<Option<V>> {
        let mut id = 0;
        let mut signal = Signal::Drive(None);
        loop {
            signal = match signal {
                Signal::Drive(input) => {
                    let cursor = &mut self.row_mut(id).cursor;
                    let next = cursor.pull(eval, input)?;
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
                    let (merge, span) = row.merge();
                    let branch = row.branch.as_ref().expect("checked source cursor");
                    let Some(side) = branch.side(merge.policy) else {
                        signal = Signal::Drive(Some(None));
                        continue;
                    };
                    eval.tick(span)?;
                    let child = match branch.children[side] {
                        Child::Unopened => {
                            let plan = merge.children[side].clone();
                            let cursor = Cursor::open(&plan, eval, span)?;
                            let child = self.push(Row::new(cursor), span)?;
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
                    Signal::Drive(None)
                }
                Signal::Return(value) => {
                    let Some(parent) = self.route.pop() else {
                        return Ok(value);
                    };
                    let child = id;
                    id = parent.row;
                    let (policy, span) = {
                        let (merge, span) = self.row(id).merge();
                        (merge.policy, span)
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
                    let next = branch.received(policy, parent.side, value, span)?;
                    if matches!(next, Signal::Drive(Some(None))) {
                        self.close_source(id);
                    }
                    next
                }
            }
        }
    }
}
