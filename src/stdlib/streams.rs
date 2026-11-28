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
    Then {
        from: Rc<Plan>,
        step: Step,
    },
}

enum Step {
    Map { callback: V, signature: Type },
    Filter { callback: V, signature: Type },
    Take(usize),
    Batch(usize),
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
    Limit(usize),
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
    unfold: Option<V>,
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
                Step::Take(n) => State::Limit(*n),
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
        let closed_before = stages
            .iter()
            .rposition(|stage| matches!(stage.state, State::Limit(0)))
            .map(|index| index + 1);
        let unfold = match &node.kind {
            Kind::Unfold { seed, .. } if closed_before.is_none() => Some(seed.clone()),
            _ => None,
        };
        Ok(Self {
            source: node,
            stages,
            index: 0,
            unfold,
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
                let Some(state) = self.unfold.take() else {
                    return Ok(None);
                };
                eval.tick(span)?;
                match unary(eval, callback, signature, state, span)? {
                    V::Optional(None) => return Ok(None),
                    V::Optional(Some(next)) => {
                        if let V::Tuple(items) = next.as_ref() {
                            if let [item, state] = &items[..] {
                                self.unfold = Some(state.clone());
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
            Kind::Then { .. } => unreachable!("cursor has a root source"),
        };
        self.index += 1;
        Ok(Some(item))
    }

    fn next(&mut self, eval: &mut Eval<'_>) -> R<Option<V>> {
        'pull: loop {
            let (mut item, begin) = if self.closed_before.is_none() {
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
                    (Step::Take(_), State::Limit(left)) => {
                        debug_assert!(*left > 0);
                        *left -= 1;
                        if *left == 0 {
                            self.closed_before = Some(begin + offset + 1);
                        }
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
        (StreamMap | StreamFilter, [callback, V::Stream(from)]) => {
            Plan::make(from.node().depth + 1, Some(&inputs[0]), span, || {
                let signature = inputs[0].clone();
                let step = if op == StreamMap {
                    Step::Map {
                        callback: callback.clone(),
                        signature,
                    }
                } else {
                    Step::Filter {
                        callback: callback.clone(),
                        signature,
                    }
                };
                Kind::Then {
                    from: from.clone(),
                    step,
                }
            })
        }
        (StreamTake | StreamBatch, [count, V::Stream(from)]) => {
            let count = natural(count)?;
            let step = if op == StreamTake {
                Step::Take(count)
            } else {
                if count == 0 || count > resources::limits().max_elements {
                    return Err(error(
                        span,
                        "stream batch size must be within the collection element limit",
                    ));
                }
                Step::Batch(count)
            };
            Plan::make(from.node().depth + 1, None, span, || Kind::Then {
                from: from.clone(),
                step,
            })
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
