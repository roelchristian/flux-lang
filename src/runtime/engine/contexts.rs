//! Construction and iterative forcing of checked, immutable action plans.
//! Only explicit forcing executes a plan. Only the fallible combinators unwrap outcomes.
use super::{application::may_carry_recursive_value, succeeded, Eval};
use crate::{
    core::operation::TraversalShape,
    hir::{CoreOp, Span},
    hir_eval::{as_seq, error, invariant, resources, traversal, Action, R, V},
    types::Type,
};
use std::{cell::RefCell, mem::size_of, rc::Rc};

enum Operation {
    Pure(V),
    Join(V),
    Map {
        function: V,
        source: V,
        mode: MapMode,
    },
    Ap {
        function: V,
        source: V,
    },
    TraverseOne {
        function: Option<V>,
        source: V,
        shape: TraversalShape,
        reclaim: bool,
    },
    Gather {
        function: Option<V>,
        values: V,
        mode: GatherMode,
    },
}

#[derive(Clone, Copy)]
enum MapMode {
    Value,
    Action,
    FallibleValue,
    FallibleAction,
}

#[derive(Clone, Copy)]
enum GatherMode {
    Values { reclaim: bool },
    Results { reclaim_ok: bool, reclaim_err: bool },
}

struct Node {
    op: Operation,
    signature: Option<Type>, // concrete checked callback, specialized at construction
    span: Span,
    _storage: resources::MemoryReservation,
    next_drop: Option<Box<Node>>,
}

// The box doubles as a destruction queue entry. A series of dynamically
// constructed actions can be much deeper than any individual evaluation.
// Even a captured aggregate may indirectly own the next action. Queue a last
// reference released by a nested destructor instead of recursing in Rust.
// No allocations, eager scans of captured values, or changes to sharing.
pub(in crate::hir_eval) struct Suspension(Option<Box<Node>>);
struct DropQueue {
    draining: bool,
    next: Option<Box<Node>>,
}
thread_local! {
    static DROPS: RefCell<DropQueue> = const { RefCell::new(DropQueue { draining: false, next: None }) };
}
impl Drop for Suspension {
    fn drop(&mut self) {
        let Some(mut entry) = self.0.take() else {
            return;
        };
        DROPS.with(|queue| {
            {
                let mut q = queue.borrow_mut();
                entry.next_drop = q.next.take();
                q.next = Some(entry);
                if q.draining {
                    return;
                }
                q.draining = true;
            }
            loop {
                let entry = {
                    let mut q = queue.borrow_mut();
                    let Some(mut entry) = q.next.take() else {
                        q.draining = false;
                        return;
                    };
                    q.next = entry.next_drop.take();
                    entry
                };
                // Drop held values outside the RefCell borrow.
                drop(entry);
            }
        });
    }
}

fn node(action: &Action) -> &Node {
    let Action::Context(s) = action else {
        unreachable!("context continuation")
    };
    s.0.as_deref().expect("live suspension")
}

fn storage_bytes(callback: Option<&Type>) -> usize {
    let mut bytes = size_of::<Node>() + size_of::<Action>() + 2 * size_of::<usize>();
    if let Some(ty) = callback {
        ty.visit(|t| {
            bytes = bytes.saturating_add(size_of::<Type>());
            match t {
                Type::Nominal(id) | Type::Applied(id, _) => {
                    bytes = bytes.saturating_add(id.name.len())
                }
                Type::Record(row) => {
                    for (name, _) in &row.fields {
                        bytes = bytes
                            .saturating_add(size_of::<String>())
                            .saturating_add(name.len());
                    }
                }
                _ => (),
            }
        });
    }
    bytes
}

impl Eval<'_> {
    pub(super) fn suspend_context(
        &mut self,
        op: CoreOp,
        args: Vec<V>,
        inputs: &[Type],
        output: &Type,
        at: Span,
    ) -> R<V> {
        if op == CoreOp::ActionLift2 {
            let [callback, left, right] = args.as_slice() else {
                return Err(invariant(at, "invalid checked action lift2 arity"));
            };
            let [signature @ Type::Fun(_, remaining), left_ty, right_ty] = inputs else {
                return Err(invariant(at, "missing checked action lift2 evidence"));
            };
            let intermediate = Type::Action(remaining.clone());
            // Reuse precisely the checked map and apply plan, including force
            // order, cancellation checkpoints and storage admission.
            let functions = self.suspend_context(
                CoreOp::ActionMap,
                vec![callback.clone(), left.clone()],
                &[signature.clone(), left_ty.clone()],
                &intermediate,
                at,
            )?;
            return self.suspend_context(
                CoreOp::ActionAp,
                vec![functions, right.clone()],
                &[intermediate, right_ty.clone()],
                output,
                at,
            );
        }
        self.tick(at)?;
        let Type::Action(payload) = output else {
            return Err(invariant(
                at,
                "context constructor requires checked action result",
            ));
        };
        // The final traversal payload, not the transient callback action,
        // determines whether each completed leaf can release its frames.
        let reclaim_sequence =
            |ty: &Type| matches!(ty, Type::Seq(item) if !may_carry_recursive_value(item));
        let values_mode = GatherMode::Values {
            reclaim: reclaim_sequence(payload),
        };
        // Operation identity, never value shape, determines semantics. Input
        // and output relations have already been admitted by the HIR validator.
        let (op, signature) = match (op, args.as_slice(), inputs) {
            (id @ (CoreOp::ActionCollect | CoreOp::ActionTraverse), values, types)
                if types
                    .last()
                    .and_then(TraversalShape::of)
                    .is_some_and(|shape| shape != TraversalShape::Sequence) =>
            {
                let shape = TraversalShape::of(types.last().expect("typed source"))
                    .expect("checked traversal shape");
                let (item, _) = shape
                    .parts(payload)
                    .ok_or_else(|| invariant(at, "action traversal changed its source shape"))?;
                let (function, source, signature) = match (id, values, types) {
                    (CoreOp::ActionTraverse, [f, source], [sig @ Type::Fun(..), _]) => {
                        (Some(f.clone()), source, Some(sig))
                    }
                    (CoreOp::ActionCollect, [source], [_]) => (None, source, None),
                    _ => return Err(invariant(at, "invalid checked single-payload traversal")),
                };
                (
                    Operation::TraverseOne {
                        function,
                        source: source.clone(),
                        shape,
                        reclaim: !may_carry_recursive_value(item),
                    },
                    signature,
                )
            }

            (CoreOp::ActionPure, [value], [_]) => (Operation::Pure(value.clone()), None),
            (CoreOp::ActionJoin, [source], [Type::Action(_)]) => {
                (Operation::Join(source.clone()), None)
            }
            (
                id @ (CoreOp::ActionMap
                | CoreOp::ActionBind
                | CoreOp::ActionMapResult
                | CoreOp::ActionBindResult),
                [f, a],
                [sig @ Type::Fun(..), Type::Action(_)],
            ) => (
                Operation::Map {
                    function: f.clone(),
                    source: a.clone(),
                    mode: match id {
                        CoreOp::ActionMap => MapMode::Value,
                        CoreOp::ActionBind => MapMode::Action,
                        CoreOp::ActionMapResult => MapMode::FallibleValue,
                        _ => MapMode::FallibleAction,
                    },
                },
                Some(sig),
            ),
            (CoreOp::ActionAp, [f, a], [Type::Action(sig), Type::Action(_)])
                if matches!(sig.as_ref(), Type::Fun(..)) =>
            {
                (
                    Operation::Ap {
                        function: f.clone(),
                        source: a.clone(),
                    },
                    Some(sig.as_ref()),
                )
            }
            (CoreOp::ActionCollect, [xs], [Type::Seq(_)]) => (
                Operation::Gather {
                    function: None,
                    values: xs.clone(),
                    mode: values_mode,
                },
                None,
            ),
            (CoreOp::ActionTraverse, [f, xs], [sig @ Type::Fun(..), Type::Seq(_)]) => (
                Operation::Gather {
                    function: Some(f.clone()),
                    values: xs.clone(),
                    mode: values_mode,
                },
                Some(sig),
            ),
            (CoreOp::ActionTraverseResult, [f, xs], [sig @ Type::Fun(..), Type::Seq(_)]) => {
                let Type::Result(values, failure) = payload.as_ref() else {
                    return Err(invariant(at, "missing checked fallible traversal evidence"));
                };
                (
                    Operation::Gather {
                        function: Some(f.clone()),
                        values: xs.clone(),
                        mode: GatherMode::Results {
                            reclaim_ok: reclaim_sequence(values),
                            reclaim_err: !may_carry_recursive_value(failure),
                        },
                    },
                    Some(sig),
                )
            }
            _ => return Err(invariant(at, "invalid checked action combinator evidence")),
        };
        let storage = resources::reserve(storage_bytes(signature)).map_err(|m| error(at, m))?;
        Ok(V::Action(Rc::new(Action::Context(Suspension(Some(
            Box::new(Node {
                op,
                signature: signature.cloned(),
                span: at,
                _storage: storage,
                next_drop: None,
            }),
        ))))))
    }

    fn invoke_context(&mut self, plan: &Node, f: V, arg: V) -> R<V> {
        let Some(Type::Fun(input, output)) = &plan.signature else {
            return Err(invariant(
                plan.span,
                "missing checked action callback signature",
            ));
        };
        self.stream_frame_scope(output, |eval| {
            eval.apply_unary(
                f,
                arg,
                input.as_ref().clone(),
                output.as_ref().clone(),
                plan.span,
            )
        })
    }

    pub(super) fn force_context(&mut self, action: Rc<Action>, at: Span) -> R<V> {
        // Nested dynamic forcing through a user callback/ordinary block must
        // still use the evaluator's depth guard. Static plan edges below are
        // traversed iteratively, not via recursive calls to execute().
        self.with_expression(at, |eval| eval.interpret_suspension(action, at))
    }

    fn interpret_suspension(&mut self, action: Rc<Action>, at: Span) -> R<V> {
        let mut stack = Stack(resources::TrackedVec::new());
        let mut cursor = Cursor::Force(V::Action(action));
        loop {
            // Each logical force/continuation is fueled. This is also a
            // Fundamenta cancellation checkpoint, before any later effect.
            self.tick(at)?;
            cursor = match cursor {
                Cursor::Force(V::Action(a)) if matches!(a.as_ref(), Action::Context(_)) => {
                    match &node(&a).op {
                        Operation::Pure(value) => Cursor::Return(value.clone()),
                        Operation::Join(source)
                        | Operation::Map { source, .. }
                        | Operation::Ap {
                            function: source, ..
                        } => {
                            let child = source.clone();
                            stack.push(Pending::Callback(a), self, at)?;
                            Cursor::Force(child)
                        }
                        Operation::TraverseOne {
                            function,
                            source,
                            shape,
                            reclaim,
                        } => match traversal::selected(source, *shape, node(&a).span)? {
                            None => Cursor::Return(source.clone()),
                            Some(value) => {
                                let frame_mark = self.frames.len();
                                stack.push(
                                    Pending::RebuildTraversal {
                                        shape: *shape,
                                        reclaim: *reclaim,
                                        frame_mark,
                                        origin: node(&a).span,
                                    },
                                    self,
                                    at,
                                )?;
                                let child = match function {
                                    Some(callback) => self.invoke_context(
                                        node(&a),
                                        callback.clone(),
                                        value.clone(),
                                    )?,
                                    None => value.clone(),
                                };
                                Cursor::Force(child)
                            }
                        },
                        Operation::Gather { values, .. } => {
                            let n = as_seq(values)
                                .map_err(|_| invariant(at, "expected checked traversal sequence"))?
                                .len();
                            if n > resources::limits().max_elements {
                                return Err(error(
                                    at,
                                    "action traversal exceeds collection element limit",
                                ));
                            }
                            // Output cardinality is known. Admit capacity before
                            // invoking any callback or performing source I/O.
                            let storage =
                                resources::reserve_for::<V>(n).map_err(|m| error(at, m))?;
                            let mut output = Vec::new();
                            output
                                .try_reserve_exact(n)
                                .map_err(|_| error(at, "action traversal allocation failed"))?;
                            Gather {
                                plan: a,
                                output,
                                storage,
                                frame_mark: self.frames.len(),
                            }
                            .next(self, &mut stack, at)?
                        }
                    }
                }
                // Only a leaf (block or native action) enters the ordinary
                // effect executor, retaining the original force-site span.
                Cursor::Force(leaf) => Cursor::Return(self.execute(leaf, at)?),
                Cursor::Return(value) => match stack.pop() {
                    None => return Ok(value),
                    Some(Pending::Callback(a)) => {
                        let plan = node(&a);
                        match &plan.op {
                            Operation::Join(_) => Cursor::Force(value),
                            Operation::Map { function, mode, .. } => match (mode, value) {
                                (
                                    kind @ (MapMode::FallibleValue | MapMode::FallibleAction),
                                    V::Outcome(Ok(payload)),
                                ) => {
                                    let result = self.invoke_context(
                                        plan,
                                        function.clone(),
                                        payload.as_ref().clone(),
                                    )?;
                                    if matches!(kind, MapMode::FallibleValue) {
                                        Cursor::Return(succeeded(result))
                                    } else {
                                        Cursor::Force(result)
                                    }
                                }
                                (
                                    MapMode::FallibleValue | MapMode::FallibleAction,
                                    failure @ V::Outcome(Err(_)),
                                ) => Cursor::Return(failure),
                                (MapMode::FallibleValue | MapMode::FallibleAction, _) => {
                                    return Err(invariant(
                                        plan.span,
                                        "expected checked Result from fallible action",
                                    ));
                                }
                                (mode, value) => {
                                    let result =
                                        self.invoke_context(plan, function.clone(), value)?;
                                    if matches!(mode, MapMode::Value) {
                                        Cursor::Return(result)
                                    } else {
                                        Cursor::Force(result)
                                    }
                                }
                            },
                            Operation::Ap { source, .. } => {
                                let child = source.clone();
                                stack.push(Pending::Argument(a, value), self, at)?;
                                Cursor::Force(child)
                            }
                            _ => unreachable!("callback continuation"),
                        }
                    }
                    Some(Pending::Argument(a, f)) => {
                        Cursor::Return(self.invoke_context(node(&a), f, value)?)
                    }
                    Some(Pending::Gather(gather)) => gather.accept(value, self, &mut stack, at)?,
                    Some(Pending::RebuildTraversal {
                        shape,
                        reclaim,
                        frame_mark,
                        origin,
                    }) => {
                        if reclaim {
                            self.frames.truncate(frame_mark);
                        }
                        Cursor::Return(traversal::replace(shape, value, origin)?)
                    }
                },
            };
        }
    }
}

enum Cursor {
    Force(V),
    Return(V),
}
struct Gather {
    plan: Rc<Action>,
    output: Vec<V>,
    storage: resources::MemoryReservation,
    // Before the first callback. A frame-free successful element permits
    // reclamation immediately; a frame-free error permits reclamation of
    // the whole abandoned prefix, even if its values contained closures.
    frame_mark: usize,
}
impl Gather {
    fn accept(mut self, value: V, eval: &mut Eval<'_>, stack: &mut Stack, at: Span) -> R<Cursor> {
        let plan = node(&self.plan);
        let Operation::Gather { mode, .. } = plan.op else {
            unreachable!("gather continuation")
        };
        let (value, reclaim) = match (mode, value) {
            (GatherMode::Values { reclaim }, value) => (value, reclaim),
            (GatherMode::Results { reclaim_ok, .. }, V::Outcome(Ok(value))) => {
                (value.as_ref().clone(), reclaim_ok)
            }
            (GatherMode::Results { reclaim_err, .. }, failure @ V::Outcome(Err(_))) => {
                let mark = self.frame_mark;
                // Drop abandoned values before reclaiming the frames they
                // might capture. Immutable earlier bindings cannot acquire
                // newer environments, so only the error could retain one.
                drop(self);
                if reclaim_err {
                    eval.frames.truncate(mark);
                }
                // Return the failure verbatim, including its authored origin.
                return Ok(Cursor::Return(failure));
            }
            (GatherMode::Results { .. }, _) => {
                return Err(invariant(
                    plan.span,
                    "expected checked Result from fallible traversal",
                ))
            }
        };
        if reclaim {
            eval.frames.truncate(self.frame_mark);
        }
        self.output.push(value);
        self.next(eval, stack, at)
    }

    fn next(self, eval: &mut Eval<'_>, stack: &mut Stack, at: Span) -> R<Cursor> {
        let plan = node(&self.plan);
        let Operation::Gather {
            function,
            values,
            mode,
        } = &plan.op
        else {
            unreachable!("gather continuation")
        };
        let xs =
            as_seq(values).map_err(|_| invariant(at, "expected checked traversal sequence"))?;
        let Some(x) = xs.get(self.output.len()) else {
            let output = seal_output(self.output, self.storage);
            let result = match mode {
                GatherMode::Values { .. } => output,
                GatherMode::Results { .. } => succeeded(output),
            };
            return Ok(Cursor::Return(result));
        };
        // Interleave callback construction and effect execution in source
        // order; the continuation decides whether a failed Outcome is data
        // or an absorbing Result before constructing another callback.
        let f = function.clone();
        let x = x.clone();
        let a = self.plan.clone();
        stack.push(Pending::Gather(self), eval, at)?;
        Ok(Cursor::Force(match f {
            Some(f) => eval.invoke_context(node(&a), f, x)?,
            None => x,
        }))
    }
}

// Transfer the already admitted buffer and its one lease without copying
// elements or charging again when the returned sequence is shared.
fn seal_output(values: Vec<V>, storage: resources::MemoryReservation) -> V {
    V::Sequence(resources::SharedValues::adopt(values, vec![storage]))
}

enum Pending {
    Callback(Rc<Action>),
    Argument(Rc<Action>, V),
    Gather(Gather),
    RebuildTraversal {
        shape: TraversalShape,
        reclaim: bool,
        frame_mark: usize,
        origin: Span,
    },
}
// The small continuation buffer grows only as the actual frontier deepens.
// A traversal of a million leaves reuses the same slot, not a million boxes.
struct Stack(resources::TrackedVec<Pending>);
impl Stack {
    fn push(&mut self, pending: Pending, eval: &Eval<'_>, at: Span) -> R<()> {
        let limit = usize::from(eval.max_depth.saturating_sub(eval.depth));
        if self.0.len() >= limit {
            return Err(error(
                at,
                format!("action plan depth limit ({}) exceeded", eval.max_depth),
            ));
        }
        self.0.try_push(pending).map_err(|why| error(at, why))
    }
    fn pop(&mut self) -> Option<Pending> {
        self.0.pop()
    }
}
