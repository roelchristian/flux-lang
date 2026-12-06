//! Resume a numerical method on the ordinary VM callback return stack.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::NumericalSite,
    hir_eval::{
        math::{
            numerical::{SolverProbe, SolverStep},
            regression::bootstrap::{Bootstrap, BootstrapStep},
        },
        resources,
    },
};
use std::ops::Range;

pub(super) enum NumericalArgs<'a> {
    Direct(&'a [V]),
    Stored {
        values: Vec<V>,
        storage: resources::MemoryReservation,
    },
}

impl NumericalArgs<'_> {
    fn values(&self) -> &[V] {
        match self {
            Self::Direct(values) => values,
            Self::Stored { values, .. } => values,
        }
    }

    fn callbacks(self, slots: Range<usize>, span: Span) -> R<Callbacks> {
        let invalid = || invariant(span, "missing verified numerical callback");
        let callbacks = self.values().get(slots.clone()).ok_or_else(invalid)?;
        match self {
            Self::Direct(_) => match callbacks {
                [first] => Ok(Callbacks::One(first.clone())),
                [first, derivative] => Ok(Callbacks::Two([first.clone(), derivative.clone()])),
                _ => Err(invalid()),
            },
            // Reuse the saturated argument buffer and its lease so the
            // pending token fits in the original charged return envelope.
            Self::Stored { values, storage } => Ok(Callbacks::Stored {
                values,
                slots,
                _storage: storage,
            }),
        }
    }
}

enum Callbacks {
    One(V),
    Two([V; 2]),
    Stored {
        values: Vec<V>,
        slots: Range<usize>,
        _storage: resources::MemoryReservation,
    },
}

impl Callbacks {
    fn get(&self, index: usize, span: Span) -> R<&V> {
        let callbacks = match self {
            Self::One(value) => std::slice::from_ref(value),
            Self::Two(values) => values,
            Self::Stored { values, slots, .. } => &values[slots.clone()],
        };
        callbacks
            .get(index)
            .ok_or_else(|| invariant(span, "numerical probe lacks a verified callback"))
    }
}

pub(super) struct SolverPending {
    callbacks: Callbacks,
    probe: SolverProbe,
    span: Span,
}

impl SolverPending {
    pub(super) fn accept(self, eval: &Eval<'_>, value: V) -> R<NativeStep> {
        let next = SolverStep::resume(self.probe, value, eval, self.span)?;
        solver_step(next, Some(self.callbacks), self.span, eval)
    }
}

fn solver_step(
    next: SolverStep,
    callbacks: Option<Callbacks>,
    span: Span,
    eval: &Eval<'_>,
) -> R<NativeStep> {
    match next {
        SolverStep::Done(value) => Ok(NativeStep::Done(value)),
        SolverStep::Probe {
            derivative,
            x,
            next,
        } => {
            let callbacks = callbacks
                .ok_or_else(|| invariant(span, "numerical probe lacks a verified callback"))?;
            let target = callbacks.get(usize::from(derivative), span)?;
            let signature = Type::Fun(Box::new(Type::Prim(Prim::R)), Box::new(Type::Prim(Prim::R)));
            let request =
                NativeRequest::checked(target, &signature, V::Real(x), span, eval.backend)?;
            Ok(NativeStep::Call(
                request,
                NativePending::Numerical(SolverPending {
                    callbacks,
                    probe: next,
                    span,
                }),
            ))
        }
    }
}

pub(super) struct BootstrapPending {
    callbacks: Callbacks,
    state: Bootstrap,
    span: Span,
}

impl BootstrapPending {
    pub(super) fn accept(self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let next = BootstrapStep::resume(self.state, value, eval, self.span)?;
        bootstrap_step(next, self.callbacks, self.span, eval)
    }
}

fn bootstrap_step(
    next: BootstrapStep,
    callbacks: Callbacks,
    span: Span,
    eval: &Eval<'_>,
) -> R<NativeStep> {
    match next {
        BootstrapStep::Done(value) => Ok(NativeStep::Done(value)),
        BootstrapStep::Call(sample, state) => {
            let real = Type::Prim(Prim::R);
            let signature = Type::Fun(Box::new(Type::Seq(Box::new(real.clone()))), Box::new(real));
            let request = NativeRequest::checked(
                callbacks.get(0, span)?,
                &signature,
                sample,
                span,
                eval.backend,
            )?;
            Ok(NativeStep::Call(
                request,
                NativePending::Bootstrap(BootstrapPending {
                    callbacks,
                    state,
                    span,
                }),
            ))
        }
    }
}

impl Machine<'_> {
    pub(super) fn numerical_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: NumericalSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Numerical(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified numerical return owner"))?;
        let step = prepare_numerical(eval, site.operation, NumericalArgs::Direct(&args), span)?;
        self.advance_native(eval, destination, NativeFamily::Numerical, step, None, span)
    }
}

pub(super) fn prepare_numerical(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    args: NumericalArgs<'_>,
    span: Span,
) -> R<NativeStep> {
    eval.tick(span)?;
    if operation == CoreOp::InferBootstrap {
        let next = BootstrapStep::open(args.values(), eval, span)?;
        return bootstrap_step(next, args.callbacks(3..4, span)?, span, eval);
    }
    let next = SolverStep::open(operation, args.values(), eval, span)?;
    let slots = if operation == CoreOp::NumNewton {
        0..2
    } else {
        0..1
    };
    let callbacks = matches!(next, SolverStep::Probe { .. })
        .then(|| args.callbacks(slots, span))
        .transpose()?;
    solver_step(next, callbacks, span, eval)
}
