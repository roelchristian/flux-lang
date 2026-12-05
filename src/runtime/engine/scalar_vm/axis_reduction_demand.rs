//! Advance dense accumulator callbacks in the kernel's checked lane order.
use super::super::{call_args::CallArgs, type_heap_bytes};
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::AxisReductionSite,
    hir_eval::{
        array::{AxisLane, ReductionLanes},
        resources,
    },
};

struct AxisReduction {
    lanes: ReductionLanes,
    current: Option<AxisLane>,
    seed: Option<V>,
    span: Span,
}

impl AxisReduction {
    fn next(&mut self, returned: Option<V>) -> R<Option<[V; 2]>> {
        if let Some(accumulator) = returned {
            let lane = self.current.as_mut().ok_or_else(|| {
                invariant(self.span, "axis reducer returned without an active lane")
            })?;
            if let Some(value) = self.lanes.take(lane) {
                return Ok(Some([accumulator, value]));
            }
            self.current = None;
            self.publish(Some(accumulator));
        }
        while let Some(mut lane) = self.lanes.begin(self.span)? {
            let accumulator = self.seed.clone().or_else(|| self.lanes.take(&mut lane));
            match (accumulator, self.lanes.take(&mut lane)) {
                (Some(accumulator), Some(value)) => {
                    self.current = Some(lane);
                    return Ok(Some([accumulator, value]));
                }
                (accumulator, _) => self.publish(accumulator),
            }
        }
        Ok(None)
    }

    fn publish(&mut self, accumulator: Option<V>) {
        let value = if self.seed.is_some() {
            accumulator.expect("seeded lane has an accumulator")
        } else {
            V::Optional(accumulator.map(Rc::new))
        };
        self.lanes.push(value);
    }
}

enum Stage {
    Prefix { item: V, mark: usize },
    Item { mark: Option<usize> },
}

pub(super) struct AxisReductionPending {
    state: AxisReduction,
    callback: V,
    signature: Type,
    stage: Stage,
    _storage: resources::MemoryReservation,
}

impl AxisReductionPending {
    fn request(mut self: Box<Self>, eval: &Eval<'_>, [accumulator, item]: [V; 2]) -> R<NativeStep> {
        let span = self.state.span;
        let request = if let Some(request) = NativeRequest::checked_scalar_dyadic(
            &self.callback,
            &self.signature,
            || [accumulator.clone(), item.clone()],
            span,
            eval.backend,
        )? {
            self.stage = Stage::Item { mark: None };
            request
        } else {
            self.stage = Stage::Prefix {
                item,
                mark: eval.frames.len(),
            };
            NativeRequest::checked(
                &self.callback,
                &self.signature,
                accumulator,
                span,
                eval.backend,
            )?
        };
        Ok(NativeStep::Call(
            request,
            NativePending::AxisReduction(self),
        ))
    }

    pub(super) fn accept(mut self: Box<Self>, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let span = self.state.span;
        let Type::Fun(_, residual) = &self.signature else {
            return Err(invariant(span, "axis reducer lost its checked signature"));
        };
        match std::mem::replace(&mut self.stage, Stage::Item { mark: None }) {
            Stage::Prefix { item, mark } => {
                let request = NativeRequest::checked(&value, residual, item, span, eval.backend)?;
                self.stage = Stage::Item { mark: Some(mark) };
                Ok(NativeStep::Call(
                    request,
                    NativePending::AxisReduction(self),
                ))
            }
            Stage::Item { mark } => {
                if let Some(mark) = mark {
                    let Type::Fun(_, output) = residual.as_ref() else {
                        return Err(invariant(span, "axis reducer lost its checked result type"));
                    };
                    eval.finish_checked_frame_scope(mark, &value, output);
                }
                if let Some(pair) = self.state.next(Some(value))? {
                    self.request(eval, pair)
                } else {
                    self.state.lanes.finish(span).map(NativeStep::Done)
                }
            }
        }
    }
}

impl Machine<'_> {
    pub(super) fn axis_reduction_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: AxisReductionSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified dense axis reduction");
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(invalid)?;
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::AxisReduction(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;
        let (axes, callback, seed, input, function) =
            match (site.operation, &*args, call.operands()) {
                (CoreOp::ArrayReduceAxes, [axes, callback, V::Dense(input)], [_, function, _]) => {
                    (axes, callback, None, input, function)
                }
                (
                    CoreOp::ArrayFoldAxes,
                    [axes, callback, seed, V::Dense(input)],
                    [_, function, _, _],
                ) => (axes, callback, Some(seed.clone()), input, function),
                _ => return Err(invalid()),
            };
        // Witnessed dispatch and dense kernel entry are separate charges.
        eval.tick(span)?;
        eval.tick(span)?;
        let lanes = ReductionLanes::new(axes, input, false, eval, span)?;
        let mut state = AxisReduction {
            lanes,
            current: None,
            seed,
            span,
        };
        let step = if let Some(pair) = state.next(None)? {
            let signature = eval.type_at(&eval.p.node(*function).ty, self.active.env);
            let bytes = type_heap_bytes(&signature)
                .map_err(|why| error(span, why))?
                .checked_add(size_of::<AxisReductionPending>())
                .ok_or_else(|| error(span, resources::TRACKED_MEMORY_LIMIT))?;
            let storage = resources::reserve(bytes).map_err(|why| error(span, why))?;
            Box::new(AxisReductionPending {
                state,
                callback: callback.clone(),
                signature,
                stage: Stage::Item { mark: None },
                _storage: storage,
            })
            .request(eval, pair)?
        } else {
            NativeStep::Done(state.lanes.finish(span)?)
        };
        self.advance_native(
            eval,
            destination,
            NativeFamily::AxisReduction,
            step,
            None,
            span,
        )
    }
}
