//! Construction and iterative forcing of checked, immutable action plans.
//! Only explicit forcing executes a plan. Only the fallible combinators unwrap outcomes.
use super::{application::may_carry_recursive_value, measure::Event, succeeded, Eval};
use crate::{
    core::operation::{ContextForm, ContextKind, TraversalShape},
    hir::{
        executable::{equivalent_type, ContextSite},
        CoreOp, ExprId, Span,
    },
    hir_eval::{error, invariant, resources, traversal, value::ActionFlavor, Action, R, V},
    types::Type,
};
use std::{cell::RefCell, mem::size_of, rc::Rc};

enum Operation {
    Pure(V),
    Inject(V, ContinuationPolicy),
    Join(V),
    Lift {
        source: V,
        policy: ContinuationPolicy,
    },
    Recover {
        function: V,
        source: V,
        policy: ContinuationPolicy,
    },
    Map {
        function: V,
        source: V,
        policy: ContinuationPolicy,
        flatten: bool,
    },
    Ap {
        function: V,
        source: V,
        policy: ContinuationPolicy,
    },
    TraverseOne {
        function: Option<V>,
        source: V,
        shape: TraversalShape,
        policy: ContinuationPolicy,
        reclaim_item: bool,
        reclaim_stop: bool,
    },
    Gather {
        function: Option<V>,
        values: V,
        shape: TraversalShape,
        policy: ContinuationPolicy,
        reclaim_item: bool,
        reclaim_stop: bool,
    },
}

#[derive(Clone, Copy)]
enum ContinuationPolicy {
    Ordinary,
    Result { nominal: bool },
    Optional { nominal: bool },
}

impl ContinuationPolicy {
    fn flavor(self) -> Option<ActionFlavor> {
        match self {
            Self::Result { nominal: true } => Some(ActionFlavor::Result),
            Self::Optional { nominal: true } => Some(ActionFlavor::Optional),
            _ => None,
        }
    }

    fn force_operand(self, value: V, at: Span) -> R<V> {
        match (self.flavor(), value) {
            (None, value @ V::Action(_)) => Ok(value),
            (Some(expected), V::ComposedAction(flavor, action)) if flavor == expected => {
                Ok(V::Action(action))
            }
            _ => Err(invariant(at, "unexpected checked action representation")),
        }
    }

    fn plan_value(self, action: Rc<Action>) -> V {
        match self.flavor() {
            Some(flavor) => V::ComposedAction(flavor, action),
            None => V::Action(action),
        }
    }

    // Return an absorbing value as data, never as a runtime error. Returning
    // the original Outcome also preserves its authored failure provenance.
    fn peel(self, value: V, at: Span) -> R<Result<V, V>> {
        match (self, value) {
            (Self::Ordinary, v) => Ok(Ok(v)),
            (Self::Result { .. }, V::Outcome(Ok(v)))
            | (Self::Optional { .. }, V::Optional(Some(v))) => Ok(Ok(v.as_ref().clone())),
            (Self::Result { .. }, v @ V::Outcome(Err(_)))
            | (Self::Optional { .. }, v @ V::Optional(None)) => Ok(Err(v)),
            (Self::Result { .. }, _) => Err(invariant(
                at,
                "expected checked Result from fallible action",
            )),
            (Self::Optional { .. }, _) => Err(invariant(
                at,
                "expected checked Optional from optional action",
            )),
        }
    }

    fn wrap(self, value: V) -> V {
        match self {
            Self::Ordinary => value,
            Self::Result { .. } => succeeded(value),
            Self::Optional { .. } => V::Optional(Some(Rc::new(value))),
        }
    }
}

struct Node {
    op: Operation,
    signature: Option<Type>, // concrete checked callback, specialized at construction
    span: Span,
    vm_owner: Option<ContextSite>,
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
    pub(super) fn construct_referenced_context(
        &mut self,
        (op, declared, origin): (CoreOp, &Type, ExprId),
        args: Vec<V>,
        inputs: &[Type],
        output: &Type,
        span: Span,
    ) -> R<V> {
        let invalid = || invariant(span, "invalid verified action reference application");
        let owner = ContextSite::admit_reference_instance(self.p, origin, op, declared)
            .ok_or_else(invalid)?;
        let result = inputs.iter().try_fold(declared, |rest, actual| {
            let Type::Fun(input, next) = rest else {
                return None;
            };
            equivalent_type(input, actual).then_some(next.as_ref())
        });
        if result.is_none_or(|result| !equivalent_type(result, output)) {
            return Err(invalid());
        }
        let mut value = self.suspend_context(op, args, inputs, output, span)?;
        self.install_context_owner(&mut value, owner, span)?;
        Ok(value)
    }

    pub(super) fn install_context_owner(
        &self,
        value: &mut V,
        owner: ContextSite,
        span: Span,
    ) -> R<()> {
        // A conversion retains the same action and its existing owner.
        if owner
            .op
            .context_signature()
            .is_some_and(|context| matches!(context.form, ContextForm::Wrap | ContextForm::Unwrap))
        {
            return Ok(());
        }
        own_context(value, owner, span)?;
        self.record(Event::VmContextActionConstructed);
        Ok(())
    }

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
        let Some(context) = op.context_signature().filter(|sig| sig.action()) else {
            return Err(invariant(at, "invalid checked action combinator evidence"));
        };
        let kind = context.kind;
        let policy = match kind {
            ContextKind::Action => ContinuationPolicy::Ordinary,
            ContextKind::ActionResult => ContinuationPolicy::Result { nominal: false },
            ContextKind::ActionOptional => ContinuationPolicy::Optional { nominal: false },
            ContextKind::ActRes => ContinuationPolicy::Result { nominal: true },
            ContextKind::ActOpt => ContinuationPolicy::Optional { nominal: true },
            _ => return Err(invariant(at, "expected checked action context")),
        };
        if let (ContextForm::Wrap, [V::Action(action)]) = (context.form, args.as_slice()) {
            return Ok(policy.plan_value(action.clone()));
        }
        if let (ContextForm::Unwrap, [source]) = (context.form, args.as_slice()) {
            return policy.force_operand(source.clone(), at);
        }
        let Some((payload, error_type)) = kind.parts(output) else {
            return Err(invariant(
                at,
                "context constructor requires checked action result",
            ));
        };
        // The final payload determines whether each completed leaf can
        // release its frames. Only a Result error may retain frames on stop.
        let reclaim_stop = error_type.is_none_or(|ty| !may_carry_recursive_value(ty));
        let gather = |function: Option<V>, values: V, shape: TraversalShape| Operation::Gather {
            function,
            values,
            shape,
            policy,
            reclaim_item: shape
                .parts(payload)
                .is_some_and(|(item, _)| !may_carry_recursive_value(item)),
            reclaim_stop,
        };
        // The descriptor decides whether the checked source is traversed as a
        // sequence or as an at-most-one structure. The plan retains its
        // explicitly selected effect policy in either case.
        let traversal_shape = inputs
            .last()
            .and_then(|source| context.traversal_shape(source));
        let many_shape = traversal_shape
            .filter(|shape| matches!(shape, TraversalShape::Sequence | TraversalShape::Dense));
        let single_shape = traversal_shape.filter(|_| many_shape.is_none());
        let (op, signature) = match (context.form, args.as_slice(), inputs) {
            (form @ (ContextForm::Collect | ContextForm::Traverse), values, types)
                if single_shape.is_some() =>
            {
                let shape = single_shape.expect("checked single-payload traversal shape");
                if matches!(shape, TraversalShape::Abstract(_)) {
                    return Err(invariant(
                        at,
                        "missing admitted structural constructor witness",
                    ));
                }
                let (item, _) = shape
                    .parts(payload)
                    .ok_or_else(|| invariant(at, "action traversal changed its source shape"))?;
                let (function, source, signature) = match (form, values, types) {
                    (ContextForm::Traverse, [f, source], [sig @ Type::Fun(..), _]) => {
                        (Some(f.clone()), source, Some(sig))
                    }
                    (ContextForm::Collect, [source], [_]) => (None, source, None),
                    _ => return Err(invariant(at, "invalid checked single-payload traversal")),
                };
                (
                    Operation::TraverseOne {
                        function,
                        source: source.clone(),
                        shape,
                        policy,
                        reclaim_item: !may_carry_recursive_value(item),
                        reclaim_stop,
                    },
                    signature,
                )
            }
            (ContextForm::Pure, [value], [_]) => (Operation::Inject(value.clone(), policy), None),
            (ContextForm::FromInner, [value], [_]) => (Operation::Pure(value.clone()), None),
            (ContextForm::Lift, [source @ V::Action(_)], [Type::Action(_)]) => (
                Operation::Lift {
                    source: source.clone(),
                    policy,
                },
                None,
            ),
            (ContextForm::Recover, [handler, source], [sig @ Type::Fun(..), _]) => (
                Operation::Recover {
                    function: handler.clone(),
                    source: policy.force_operand(source.clone(), at)?,
                    policy,
                },
                Some(sig),
            ),
            (ContextForm::Join, [source], [Type::Action(_)]) => {
                (Operation::Join(source.clone()), None)
            }
            (form @ (ContextForm::Map | ContextForm::Bind), [f, a], [sig @ Type::Fun(..), _]) => (
                Operation::Map {
                    function: f.clone(),
                    source: policy.force_operand(a.clone(), at)?,
                    policy,
                    flatten: form == ContextForm::Bind,
                },
                Some(sig),
            ),
            (ContextForm::Apply, [f, a], [function_ty, _]) => {
                let Some((sig @ Type::Fun(..), _)) = kind.parts(function_ty) else {
                    return Err(invariant(at, "missing checked action application evidence"));
                };
                (
                    Operation::Ap {
                        function: policy.force_operand(f.clone(), at)?,
                        source: policy.force_operand(a.clone(), at)?,
                        policy,
                    },
                    Some(sig),
                )
            }
            (ContextForm::Collect, [xs], [_]) if many_shape.is_some() => (
                gather(None, xs.clone(), many_shape.expect("checked gather shape")),
                None,
            ),
            (ContextForm::Traverse, [f, xs], [sig @ Type::Fun(..), _]) if many_shape.is_some() => (
                gather(
                    Some(f.clone()),
                    xs.clone(),
                    many_shape.expect("checked gather shape"),
                ),
                Some(sig),
            ),
            _ => return Err(invariant(at, "invalid checked action combinator evidence")),
        };
        let storage = resources::reserve(storage_bytes(signature)).map_err(|m| error(at, m))?;
        Ok(
            policy.plan_value(Rc::new(Action::Context(Suspension(Some(Box::new(Node {
                op,
                signature: signature.cloned(),
                span: at,
                vm_owner: None,
                _storage: storage,
                next_drop: None,
            })))))),
        )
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
        let mut cursor = ContextCursor::new(action, at, false);
        loop {
            let (demand, pending) = match cursor.step(self)? {
                ContextStep::Done(value) => return Ok(value),
                ContextStep::Request(demand, pending) => (demand, pending),
            };
            let result = match demand {
                // An implicit plan edge, not another authored Execute.
                Demand::Force(action) => self.execute(action, pending.at),
                Demand::Invoke {
                    plan,
                    function,
                    argument,
                } => self.invoke_context(node(&plan), function, argument),
            };
            cursor = pending.accept(result)?;
        }
    }
}

/// Only VM-owned construction may stamp a plan. The shared constructor
/// always returns a fresh node for the admitted forms.
pub(super) fn own_context(value: &mut V, owner: ContextSite, span: Span) -> R<()> {
    let action = match value {
        V::Action(action) | V::ComposedAction(_, action) => action,
        _ => {
            return Err(invariant(
                span,
                "verified context did not construct an action",
            ))
        }
    };
    let plan = fresh_context(action, span)?;
    if owner.op == CoreOp::ActionLift2 {
        // The checked lift builds a fresh map inside its outer apply. Both
        // stages retain the same source and their separate checked signatures.
        let Operation::Ap {
            function: V::Action(map),
            ..
        } = &mut plan.op
        else {
            return Err(invariant(span, "verified action lift lost its map stage"));
        };
        let map = fresh_context(map, span)?;
        if !matches!(map.op, Operation::Map { .. }) {
            return Err(invariant(
                span,
                "verified action lift has an invalid map stage",
            ));
        }
        map.vm_owner = Some(owner);
    }
    plan.vm_owner = Some(owner);
    Ok(())
}

fn fresh_context(action: &mut Rc<Action>, span: Span) -> R<&mut Node> {
    let Some(Action::Context(suspension)) = Rc::get_mut(action) else {
        return Err(invariant(span, "verified context action is not fresh"));
    };
    let plan = suspension
        .0
        .as_deref_mut()
        .ok_or_else(|| invariant(span, "verified context action is empty"))?;
    if plan.span != span || plan.vm_owner.is_some() {
        return Err(invariant(
            span,
            "verified context lost its construction origin",
        ));
    }
    Ok(plan)
}

pub(super) fn checked_callback(plan: &Action, at: Span) -> R<(ContextSite, &Type)> {
    let plan = node(plan);
    let site = plan
        .vm_owner
        .ok_or_else(|| invariant(at, "context callback has no VM owner"))?;
    Ok((
        site,
        plan.signature
            .as_ref()
            .ok_or_else(|| invariant(at, "context callback signature is absent"))?,
    ))
}

pub(super) struct ContextCursor {
    stack: Stack,
    next: Cursor,
    at: Span,
    vm_only: bool,
}

pub(super) enum ContextStep {
    Done(V),
    Request(Demand, PendingReturn),
}

impl ContextCursor {
    pub(super) fn new(action: Rc<Action>, at: Span, vm_only: bool) -> Self {
        Self {
            stack: Stack(resources::TrackedVec::new()),
            next: Cursor::Force(V::Action(action)),
            at,
            vm_only,
        }
    }

    pub(super) fn step(mut self, eval: &mut Eval<'_>) -> R<ContextStep> {
        Ok(
            match advance_action(eval, self.next, &mut self.stack, self.at, self.vm_only)? {
                ActionStep::Done(value) => ContextStep::Done(value),
                ActionStep::Request(request) => {
                    let (demand, pending) = request.park(self.stack, self.at, self.vm_only);
                    ContextStep::Request(demand, pending)
                }
            },
        )
    }
}

enum ActionStep {
    Done(V),
    Request(ActionRequest),
}

/// A native cursor requests execution work; it does not invoke Flux or
/// enter a host adapter. Keep the authored operation and signature owner
/// alive until the callback request has finished.
pub(super) enum Demand {
    Force(V),
    Invoke {
        plan: Rc<Action>,
        function: V,
        argument: V,
    },
}

enum AfterReturn {
    Plain,
    Wrap(ContinuationPolicy),
    Force(ContinuationPolicy),
}

#[must_use]
struct ActionRequest {
    demand: Demand,
    after: AfterReturn,
}

impl ActionRequest {
    fn invoke(plan: Rc<Action>, function: V, argument: V, after: AfterReturn) -> Cursor {
        Cursor::Request(Self {
            demand: Demand::Invoke {
                plan,
                function,
                argument,
            },
            after,
        })
    }

    fn park(self, stack: Stack, at: Span, vm_only: bool) -> (Demand, PendingReturn) {
        let resume_at = match &self.demand {
            Demand::Force(_) => at,
            Demand::Invoke { plan, .. } => node(plan).span,
        };
        (
            self.demand,
            PendingReturn {
                stack,
                at,
                resume_at,
                after: self.after,
                vm_only,
            },
        )
    }
}

/// Exactly one consumer owns the tracked continuation stack and receives
/// the result. A fatal child drops the stack; it never reenters the cursor.
#[must_use]
pub(super) struct PendingReturn {
    stack: Stack,
    pub(super) at: Span,
    pub(super) resume_at: Span,
    after: AfterReturn,
    vm_only: bool,
}

impl PendingReturn {
    pub(super) fn accept(self, result: R<V>) -> R<ContextCursor> {
        let value = result?;
        let next = match self.after {
            AfterReturn::Plain => Cursor::Return(value),
            AfterReturn::Wrap(policy) => Cursor::Return(policy.wrap(value)),
            AfterReturn::Force(policy) => {
                Cursor::Force(policy.force_operand(value, self.resume_at)?)
            }
        };
        Ok(ContextCursor {
            stack: self.stack,
            next,
            at: self.at,
            vm_only: self.vm_only,
        })
    }
}

fn traversal_child(
    plan: Rc<Action>,
    function: Option<V>,
    value: V,
    policy: ContinuationPolicy,
) -> R<Cursor> {
    Ok(match function {
        Some(function) => ActionRequest::invoke(plan, function, value, AfterReturn::Force(policy)),
        None => Cursor::Force(policy.force_operand(value, node(&plan).span)?),
    })
}

// Keep the state in the driver across ordinary plan turns. Only the value
// crosses each return; the stack moves only at actual execution requests.
#[inline(always)]
fn advance_action(
    eval: &mut Eval<'_>,
    mut cursor: Cursor,
    stack: &mut Stack,
    at: Span,
    vm_only: bool,
) -> R<ActionStep> {
    loop {
        // The demand was created inside the preceding metered transition.
        // Returning it to the driver is not a new poll or logical turn.
        if let Cursor::Request(request) = cursor {
            return Ok(ActionStep::Request(request));
        }
        // Each logical force/continuation is fueled. This is also a
        // Fundamenta cancellation checkpoint, before any later effect.
        eval.tick(at)?;
        cursor = match cursor {
            Cursor::Force(V::Action(a)) if matches!(a.as_ref(), Action::Context(_)) => {
                let plan = node(&a);
                if vm_only && plan.vm_owner.is_none() {
                    return Err(invariant(at, "context plan has no verified VM origin"));
                }
                match &plan.op {
                    Operation::Pure(value) => Cursor::Return(value.clone()),
                    Operation::Inject(value, policy) => Cursor::Return(policy.wrap(value.clone())),
                    Operation::Join(source)
                    | Operation::Lift { source, .. }
                    | Operation::Recover { source, .. }
                    | Operation::Map { source, .. }
                    | Operation::Ap {
                        function: source, ..
                    } => {
                        let child = source.clone();
                        stack.push(Pending::Callback(a), eval, at)?;
                        Cursor::Force(child)
                    }
                    Operation::TraverseOne {
                        function,
                        source,
                        shape,
                        policy,
                        reclaim_item,
                        reclaim_stop,
                    } => match traversal::selected(source, *shape, node(&a).span)? {
                        None => Cursor::Return(policy.wrap(source.clone())),
                        Some(value) => {
                            let frame_mark = eval.frames.len();
                            stack.push(
                                Pending::RebuildTraversal {
                                    shape: *shape,
                                    policy: *policy,
                                    reclaim_item: *reclaim_item,
                                    reclaim_stop: *reclaim_stop,
                                    frame_mark,
                                    origin: node(&a).span,
                                },
                                eval,
                                at,
                            )?;
                            traversal_child(a.clone(), function.clone(), value.clone(), *policy)?
                        }
                    },
                    Operation::Gather { values, shape, .. } => {
                        let n = traversal::Many::admit(values, *shape, at)?.len();
                        if n > resources::limits().max_elements {
                            return Err(error(
                                at,
                                "action traversal exceeds collection element limit",
                            ));
                        }
                        // Output cardinality is known. Admit capacity before
                        // invoking any callback or performing source I/O.
                        let storage = resources::reserve_for::<V>(n).map_err(|m| error(at, m))?;
                        let mut output = Vec::new();
                        output
                            .try_reserve_exact(n)
                            .map_err(|_| error(at, "action traversal allocation failed"))?;
                        Gather {
                            plan: a,
                            output,
                            storage,
                            frame_mark: eval.frames.len(),
                        }
                        .next(eval, stack, at)?
                    }
                }
            }
            // Return the ordinary action before dispatch. The driver
            // restores this exact continuation only after force succeeds.
            Cursor::Force(action) => {
                return Ok(ActionStep::Request(ActionRequest {
                    demand: Demand::Force(action),
                    after: AfterReturn::Plain,
                }));
            }
            Cursor::Return(value) => match stack.pop() {
                None => return Ok(ActionStep::Done(value)),
                Some(Pending::Callback(a)) => {
                    let plan = node(&a);
                    match &plan.op {
                        Operation::Join(_) => Cursor::Force(value),
                        Operation::Lift { policy, .. } => Cursor::Return(policy.wrap(value)),
                        Operation::Recover {
                            function, policy, ..
                        } => match policy.peel(value.clone(), plan.span)? {
                            Ok(_) => Cursor::Return(value),
                            Err(stop) => {
                                let payload = match stop {
                                    V::Outcome(Err(failure)) => failure.payload.as_ref().clone(),
                                    V::Optional(None) => V::Unit,
                                    _ => {
                                        return Err(invariant(
                                            plan.span,
                                            "invalid checked recovery",
                                        ))
                                    }
                                };
                                ActionRequest::invoke(
                                    a.clone(),
                                    function.clone(),
                                    payload,
                                    AfterReturn::Force(*policy),
                                )
                            }
                        },
                        Operation::Map {
                            function,
                            policy,
                            flatten,
                            ..
                        } => match policy.peel(value, plan.span)? {
                            Err(stop) => Cursor::Return(stop),
                            Ok(payload) => {
                                let after = if *flatten {
                                    AfterReturn::Force(*policy)
                                } else {
                                    AfterReturn::Wrap(*policy)
                                };
                                ActionRequest::invoke(a.clone(), function.clone(), payload, after)
                            }
                        },
                        Operation::Ap { source, policy, .. } => {
                            match policy.peel(value, plan.span)? {
                                Err(stop) => Cursor::Return(stop),
                                Ok(f) => {
                                    let child = source.clone();
                                    stack.push(Pending::Argument(a, f), eval, at)?;
                                    Cursor::Force(child)
                                }
                            }
                        }
                        _ => unreachable!("callback continuation"),
                    }
                }
                Some(Pending::Argument(a, f)) => {
                    let plan = node(&a);
                    let Operation::Ap { policy, .. } = plan.op else {
                        unreachable!("argument continuation")
                    };
                    match policy.peel(value, plan.span)? {
                        Err(stop) => Cursor::Return(stop),
                        Ok(payload) => {
                            ActionRequest::invoke(a.clone(), f, payload, AfterReturn::Wrap(policy))
                        }
                    }
                }
                Some(Pending::Gather(gather)) => gather.accept(value, eval, stack, at)?,
                Some(Pending::RebuildTraversal {
                    shape,
                    policy,
                    reclaim_item,
                    reclaim_stop,
                    frame_mark,
                    origin,
                }) => match policy.peel(value, origin)? {
                    Ok(value) => {
                        if reclaim_item {
                            eval.frames.truncate(frame_mark);
                        }
                        Cursor::Return(policy.wrap(traversal::replace(shape, value, origin)?))
                    }
                    Err(stop) => {
                        if reclaim_stop {
                            eval.frames.truncate(frame_mark);
                        }
                        Cursor::Return(stop)
                    }
                },
            },
            Cursor::Request(_) => unreachable!("unmetered demand returned above"),
        };
    }
}

enum Cursor {
    Force(V),
    Return(V),
    Request(ActionRequest),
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
        let Operation::Gather {
            policy,
            reclaim_item,
            reclaim_stop,
            ..
        } = plan.op
        else {
            unreachable!("gather continuation")
        };
        let value = match policy.peel(value, plan.span)? {
            Err(stop) => {
                let mark = self.frame_mark;
                // Drop abandoned values before reclaiming the frames they
                // might capture. Only the absorbing value could retain one.
                drop(self);
                if reclaim_stop {
                    eval.frames.truncate(mark);
                }
                return Ok(Cursor::Return(stop));
            }
            Ok(value) => value,
        };
        if reclaim_item {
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
            shape,
            policy,
            ..
        } = &plan.op
        else {
            unreachable!("gather continuation")
        };
        let source = traversal::Many::admit(values, *shape, at)?;
        let Some(x) = source.get(self.output.len()) else {
            let cells = resources::SharedValues::adopt(self.output, vec![self.storage]);
            let output = source.rebuild(cells, plan.span)?;
            return Ok(Cursor::Return(policy.wrap(output)));
        };
        // Interleave callback construction and effect execution in source
        // order; the continuation can stop before constructing another
        // callback, depending on the explicitly selected context policy.
        let f = function.clone();
        let a = self.plan.clone();
        let policy = *policy;
        stack.push(Pending::Gather(self), eval, at)?;
        traversal_child(a, f, x, policy)
    }
}

enum Pending {
    Callback(Rc<Action>),
    Argument(Rc<Action>, V),
    Gather(Gather),
    RebuildTraversal {
        shape: TraversalShape,
        policy: ContinuationPolicy,
        reclaim_item: bool,
        reclaim_stop: bool,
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
