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

const STAGES: usize = 128;

pub(in crate::hir_eval) struct Plan(Option<Box<Node>>);

struct Node {
    kind: Kind,
    span: Span,
    depth: usize,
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
        depth: usize,
        signature: Option<&Type>,
        span: Span,
        kind: impl FnOnce() -> Kind,
    ) -> R<V> {
        Self::make_with_extra(depth, signature, 0, span, kind)
    }

    fn make_with_extra(
        depth: usize,
        signature: Option<&Type>,
        extra_bytes: usize,
        span: Span,
        kind: impl FnOnce() -> Kind,
    ) -> R<V> {
        if depth > STAGES {
            return Err(error(span, "stream plan stage limit exceeded"));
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
            depth,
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
}

struct Stage<'a> {
    step: &'a Step,
    span: Span,
    state: State,
}

struct Cursor<'a> {
    source: &'a Node,
    stages: TrackedVec<Stage<'a>>,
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

impl<'a> Cursor<'a> {
    fn open(plan: &'a Plan, eval: &mut Eval<'_>, span: Span) -> R<Self> {
        let mut node = plan.node();
        let mut stages =
            TrackedVec::try_with_capacity(node.depth).map_err(|why| error(span, why))?;
        while let Kind::Then { from, step } = &node.kind {
            eval.tick(node.span)?;
            let state = match step {
                Step::Take(n) => State::Take(*n),
                Step::Drop(n) => State::Drop(*n),
                Step::Scan(_) => State::Scan(None),
                Step::Batch(_) => State::Buffer(TrackedVec::new()),
                _ => State::Pass,
            };
            stages
                .try_push(Stage {
                    step,
                    span: node.span,
                    state,
                })
                .map_err(|why| error(span, why))?;
            node = from.node();
        }
        stages.reverse();
        let pending_scan = stages
            .iter()
            .rposition(|stage| matches!(stage.state, State::Scan(None)));
        let closed_before = stages
            .iter()
            .rposition(|stage| matches!(stage.state, State::Take(0)))
            .map(|index| index + 1);
        let source_state = match &node.kind {
            Kind::Unfold { seed, .. } if closed_before.is_none() => Some(seed.clone()),
            _ => None,
        };
        Ok(Self {
            source: node,
            stages,
            index: 0,
            source_state,
            pending_scan,
            closed_before,
        })
    }

    fn source_value(&mut self, eval: &mut Eval<'_>) -> R<Option<V>> {
        let span = self.source.span;
        let item = match &self.source.kind {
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
            Kind::Unfold {
                callback,
                signature,
                ..
            } => {
                let Some(state) = self.source_state.take() else {
                    return Ok(None);
                };
                eval.tick(span)?;
                match unary(eval, callback, signature, state, span)? {
                    V::Optional(None) => return Ok(None),
                    V::Optional(Some(next)) => {
                        if let V::Tuple(items) = next.as_ref() {
                            if let [item, state] = &items[..] {
                                self.source_state = Some(state.clone());
                                return Ok(Some(item.clone()));
                            }
                        }
                        return Err(invariant(span, "stream unfold returned an invalid step"));
                    }
                    _ => {
                        return Err(invariant(
                            span,
                            "stream unfold returned a non-optional value",
                        ))
                    }
                }
            }
            Kind::Iterate {
                seed,
                callback,
                signature,
            } => {
                eval.tick(span)?;
                let value = if let Some(previous) = self.source_state.take() {
                    unary(eval, callback, signature, previous, span)?
                } else {
                    seed.clone()
                };
                self.source_state = Some(value.clone());
                return Ok(Some(value));
            }
            Kind::Repeat(item) => {
                eval.tick(span)?;
                return Ok(Some(item.clone()));
            }
            Kind::Then { .. } => unreachable!("cursor has a root source"),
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
        let (Step::Scan(scan), State::Scan(value)) = (stage.step, &mut stage.state) else {
            unreachable!("checked pending scan")
        };
        eval.tick(stage.span)?;
        *value = Some(scan.seed.clone());
        Ok(Some((scan.seed.clone(), index + 1)))
    }

    fn next(&mut self, eval: &mut Eval<'_>) -> R<Option<V>> {
        'pull: loop {
            let (mut item, begin) = if let Some(seed) = self.scan_seed(eval)? {
                seed
            } else if self.closed_before.is_none() {
                match self.source_value(eval)? {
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
                    return Ok(None);
                };
                (freeze(values), start + index + 1)
            };
            for (offset, stage) in self.stages[begin..].iter_mut().enumerate() {
                let span = stage.span;
                eval.tick(span)?;
                match (stage.step, &mut stage.state) {
                    (
                        Step::Map {
                            callback,
                            signature,
                        },
                        State::Pass,
                    ) => {
                        item = unary(eval, callback, signature, item, span)?;
                    }
                    (
                        Step::Filter {
                            callback,
                            signature,
                        },
                        State::Pass,
                    ) => {
                        let result = unary(eval, callback, signature, item.clone(), span)?;
                        match result {
                            V::Bool(true) => {}
                            V::Bool(false) => continue 'pull,
                            _ => {
                                return Err(invariant(span, "stream filter returned a non-Boolean"))
                            }
                        }
                    }
                    (
                        Step::TakeWhile {
                            callback,
                            signature,
                        },
                        State::Pass,
                    ) => match unary(eval, callback, signature, item.clone(), span)? {
                        V::Bool(true) => {}
                        V::Bool(false) => {
                            self.closed_before = Some(begin + offset + 1);
                            continue 'pull;
                        }
                        _ => {
                            return Err(invariant(span, "stream takewhile returned a non-Boolean"))
                        }
                    },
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
                    (Step::Scan(scan), State::Scan(accumulator)) => {
                        let previous = accumulator.take().expect("scan seed emitted first");
                        let next = scan.advance(eval, previous, item, span)?;
                        *accumulator = Some(next.clone());
                        item = next;
                    }
                    (Step::Batch(size), State::Buffer(values)) => {
                        values.try_push(item).map_err(|why| error(span, why))?;
                        if values.len() < *size {
                            continue 'pull;
                        }
                        item = freeze(values);
                    }
                    _ => unreachable!("checked stream cursor stage"),
                }
            }
            return Ok(Some(item));
        }
    }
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
            Plan::make(0, None, span, || Kind::Sequence(values.clone()))
        }
        (StreamRange, [first, count]) => {
            let count = natural(count)?;
            Plan::make(0, None, span, || Kind::Range {
                first: first.clone(),
                count,
            })
        }
        (StreamUnfold, [seed, callback]) => {
            Plan::make(0, Some(&inputs[1]), span, || Kind::Unfold {
                seed: seed.clone(),
                callback: callback.clone(),
                signature: inputs[1].clone(),
            })
        }
        (StreamIterate, [callback, seed]) => {
            Plan::make(0, Some(&inputs[0]), span, || Kind::Iterate {
                seed: seed.clone(),
                callback: callback.clone(),
                signature: inputs[0].clone(),
            })
        }
        (StreamRepeat, [item]) => Plan::make(0, None, span, || Kind::Repeat(item.clone())),
        (StreamMap | StreamFilter | StreamTakeWhile, [callback, V::Stream(from)]) => {
            Plan::make(from.node().depth + 1, Some(&inputs[0]), span, || {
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
        (StreamTake | StreamDrop | StreamBatch, [count, V::Stream(from)]) => {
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
                _ => unreachable!("checked stream count operation"),
            };
            Plan::make(from.node().depth + 1, None, span, || Kind::Then {
                from: from.clone(),
                step,
            })
        }
        (StreamScan, [callback, seed, V::Stream(from)]) => Plan::make_with_extra(
            from.node().depth + 1,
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
            let mut cursor = Cursor::open(plan, eval, span)?;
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
            let mut cursor = Cursor::open(plan, eval, span)?;
            let mut values = TrackedVec::new();
            while let Some(item) = cursor.next(eval)? {
                if values.len() == resources::limits().max_elements {
                    return Err(error(span, "stream collection element limit exceeded"));
                }
                values.try_push(item).map_err(|why| error(span, why))?;
            }
            Ok(V::Sequence(SharedValues::from_tracked(values)))
        }
        _ => Err(invariant(span, "invalid checked stream operands")),
    }
}
