//! Construction and iterative forcing of checked, immutable action plans.
//! Only an explicit force enters this interpreter. Outcome payloads are data.
use super::{application::may_carry_recursive_value, Eval};
use crate::{
    hir::{CoreOp, Span},
    hir_eval::{as_seq, error, invariant, resources, Action, R, V},
    types::Type,
};
use std::{cell::RefCell, mem::size_of, rc::Rc};

enum Operation {
    Pure(V),
    Map {
        function: V,
        source: V,
        bind: bool,
    },
    Ap {
        function: V,
        source: V,
    },
    Gather {
        function: Option<V>,
        values: V,
        reclaim: bool,
    },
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
        self.tick(at)?;
        if !matches!(output, Type::Action(_)) {
            return Err(invariant(
                at,
                "context constructor requires checked action result",
            ));
        }
        // The final traversal element, not the transient callback action,
        // determines whether each completed leaf can release its frames.
        let reclaim = matches!(output, Type::Action(payload)
            if matches!(payload.as_ref(), Type::Seq(item) if !may_carry_recursive_value(item)));
        // Operation identity, never value shape, determines semantics. Input
        // and output relations have already been admitted by the HIR validator.
        let (op, signature) = match (op, args.as_slice(), inputs) {
            (CoreOp::ActionPure, [value], [_]) => (Operation::Pure(value.clone()), None),
            (
                id @ (CoreOp::ActionMap | CoreOp::ActionBind),
                [f, a],
                [sig @ Type::Fun(..), Type::Action(_)],
            ) => (
                Operation::Map {
                    function: f.clone(),
                    source: a.clone(),
                    bind: id == CoreOp::ActionBind,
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
                    reclaim,
                },
                None,
            ),
            (CoreOp::ActionTraverse, [f, xs], [sig @ Type::Fun(..), Type::Seq(_)]) => (
                Operation::Gather {
                    function: Some(f.clone()),
                    values: xs.clone(),
                    reclaim,
                },
                Some(sig),
            ),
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
                        Operation::Map { source, .. }
                        | Operation::Ap {
                            function: source, ..
                        } => {
                            let child = source.clone();
                            stack.push(Pending::Callback(a), self, at)?;
                            Cursor::Force(child)
                        }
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
                                frame_mark: None,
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
                            Operation::Map { function, bind, .. } => {
                                let result = self.invoke_context(plan, function.clone(), value)?;
                                if *bind {
                                    Cursor::Force(result)
                                } else {
                                    Cursor::Return(result)
                                }
                            }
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
                    Some(Pending::Gather(mut gather)) => {
                        if let Some(mark) = gather.frame_mark.take() {
                            self.frames.truncate(mark);
                        }
                        gather.output.push(value);
                        gather.next(self, &mut stack, at)?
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
    frame_mark: Option<usize>,
}
impl Gather {
    fn next(mut self, eval: &mut Eval<'_>, stack: &mut Stack, at: Span) -> R<Cursor> {
        let plan = node(&self.plan);
        let Operation::Gather {
            function,
            values,
            reclaim,
        } = &plan.op
        else {
            unreachable!("gather continuation")
        };
        let xs =
            as_seq(values).map_err(|_| invariant(at, "expected checked traversal sequence"))?;
        let Some(x) = xs.get(self.output.len()) else {
            return Ok(Cursor::Return(seal_output(self.output, self.storage)));
        };
        // Interleave callback construction and effect execution, in source
        // order; never speculate later callbacks or treat a failed Outcome
        // as a signal to short-circuit.
        let f = function.clone();
        let x = x.clone();
        let a = self.plan.clone();
        self.frame_mark = reclaim.then_some(eval.frames.len());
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
