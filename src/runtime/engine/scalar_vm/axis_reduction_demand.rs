//! Advance dense accumulator callbacks in the kernel's checked lane order.
use super::super::{call_args::CallArgs, type_heap_bytes};
use super::{
    dyadic_demand::{DyadicReturn, DyadicStage},
    native_demand::{NativeFamily, NativePending, NativeStep},
    *,
};
use crate::{
    hir::executable::AxisReductionSite,
    hir_eval::{
        array::{
            axis, last_axis, prepare_single_axis, AxisLane, AxisPreparation, Dense, LaneOp,
            ReductionLanes, SingleAxisLanes,
        },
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

#[derive(Clone, Copy)]
enum AxisMode {
    Reduce,
    Fold,
    SeededScan,
    InclusiveScan,
}

struct ActiveLane {
    index: usize,
    consumed: usize,
}

struct SingleAxisReduction {
    input: Rc<Dense>,
    lanes: SingleAxisLanes,
    current: Option<ActiveLane>,
    seed: Option<V>,
    mode: AxisMode,
}

impl SingleAxisReduction {
    fn next(&mut self, eval: &mut Eval<'_>, returned: Option<V>, span: Span) -> R<Option<[V; 2]>> {
        let mut accumulator = returned;
        loop {
            if let Some(lane) = &mut self.current {
                let acc = accumulator
                    .take()
                    .ok_or_else(|| invariant(span, "dense lane lost its accumulator"))?;
                match self.mode {
                    AxisMode::SeededScan => self.lanes.emit(lane.index, lane.consumed, acc.clone()),
                    AxisMode::InclusiveScan => {
                        self.lanes.emit(lane.index, lane.consumed - 1, acc.clone())
                    }
                    _ => {}
                }
                if lane.consumed < self.lanes.width {
                    let value = self.lanes.value(&self.input, lane.index, lane.consumed);
                    lane.consumed += 1;
                    if matches!(self.mode, AxisMode::InclusiveScan) {
                        eval.charge_work(1, span)?;
                    }
                    return Ok(Some([acc, value]));
                }
                match self.mode {
                    AxisMode::Reduce => {
                        self.lanes
                            .emit(lane.index, 0, V::Optional(Some(Rc::new(acc))))
                    }
                    AxisMode::Fold => self.lanes.emit(lane.index, 0, acc),
                    _ => {}
                }
                self.current = None;
            }

            let Some(index) = self.lanes.begin(span)? else {
                return Ok(None);
            };
            let (acc, consumed) = if let Some(seed) = &self.seed {
                (seed.clone(), 0)
            } else if self.lanes.width == 0 {
                self.lanes.emit(index, 0, V::Optional(None));
                continue;
            } else {
                let first = self.lanes.value(&self.input, index, 0);
                if matches!(self.mode, AxisMode::InclusiveScan) {
                    eval.charge_work(1, span)?;
                }
                (first, 1)
            };
            accumulator = Some(acc);
            self.current = Some(ActiveLane { index, consumed });
        }
    }
}

enum AxisWork {
    Ordered(AxisReduction),
    Single(SingleAxisReduction),
}

impl AxisWork {
    fn next(&mut self, eval: &mut Eval<'_>, returned: Option<V>, span: Span) -> R<Option<[V; 2]>> {
        match self {
            Self::Ordered(work) => work.next(returned),
            Self::Single(work) => work.next(eval, returned, span),
        }
    }

    fn finish(self, span: Span) -> R<V> {
        match self {
            Self::Ordered(work) => work.lanes.finish(span),
            Self::Single(work) => work.lanes.finish(span),
        }
    }
}

pub(super) struct AxisReductionPending {
    state: AxisWork,
    span: Span,
    callback: V,
    signature: Type,
    stage: DyadicStage,
    _storage: resources::MemoryReservation,
}

impl AxisReductionPending {
    fn request(mut self: Box<Self>, eval: &Eval<'_>, pair: [V; 2]) -> R<NativeStep> {
        let (request, stage) =
            DyadicStage::request(eval, &self.callback, &self.signature, pair, self.span)?;
        self.stage = stage;
        Ok(NativeStep::Call(
            request,
            NativePending::AxisReduction(self),
        ))
    }

    pub(super) fn accept(mut self: Box<Self>, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let span = self.span;
        match self.stage.accept(eval, &self.signature, value, span)? {
            DyadicReturn::Request(request) => Ok(NativeStep::Call(
                request,
                NativePending::AxisReduction(self),
            )),
            DyadicReturn::Value(value) => {
                if let Some(pair) = self.state.next(eval, Some(value), span)? {
                    self.request(eval, pair)
                } else {
                    self.state.finish(span).map(NativeStep::Done)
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
        let operands = if AxisReductionSite::implicit_axis(site.operation) {
            call.operands()
        } else {
            call.operands().get(1..).ok_or_else(invalid)?
        };
        let (callback, input) = match operands {
            [callback, input] | [callback, _, input] => (*callback, *input),
            _ => return Err(invalid()),
        };
        let step = prepare_axis_reduction(
            eval,
            site.operation,
            &args,
            |eval| {
                (
                    eval.type_at(&eval.p.node(callback).ty, self.active.env),
                    None,
                )
            },
            |eval| eval.type_at(&eval.p.node(input).ty, self.active.env),
            span,
        )?;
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

pub(super) fn prepare_axis_reduction(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    args: &[V],
    callback_type: impl FnOnce(&Eval<'_>) -> (Type, Option<resources::MemoryReservation>),
    input_type: impl FnOnce(&Eval<'_>) -> Type,
    span: Span,
) -> R<NativeStep> {
    let invalid = || invariant(span, "invalid verified dense axis reduction");
    let (axis_value, args) = if AxisReductionSite::implicit_axis(operation) {
        (None, args)
    } else {
        let (axes, args) = args.split_first().ok_or_else(invalid)?;
        (Some(axes), args)
    };
    let (callback, seed, input) = match args {
        [callback, V::Dense(input)] => (callback, None, input),
        [callback, seed, V::Dense(input)] => (callback, Some(seed.clone()), input),
        _ => return Err(invalid()),
    };
    // Witnessed dispatch and dense kernel entry are separate charges.
    eval.tick(span)?;
    eval.tick(span)?;
    let (signature, argument_storage) = callback_type(eval);
    let mut state = if matches!(operation, CoreOp::ArrayReduceAxes | CoreOp::ArrayFoldAxes) {
        let axes = axis_value.ok_or_else(invalid)?;
        let lanes = ReductionLanes::new(axes, input, false, eval, span)?;
        AxisWork::Ordered(AxisReduction {
            lanes,
            current: None,
            seed,
            span,
        })
    } else {
        let mode = match operation {
            CoreOp::ArrayReduce | CoreOp::Reduce => AxisMode::Reduce,
            CoreOp::ArrayFold | CoreOp::Fold => AxisMode::Fold,
            CoreOp::ArrayScanAxis | CoreOp::ArrayScan | CoreOp::Scan => AxisMode::SeededScan,
            CoreOp::ArrayInclusiveScanAxis => AxisMode::InclusiveScan,
            _ => return Err(invalid()),
        };
        let input_ty = input_type(eval);
        let item = input_ty.array_element().ok_or_else(invalid)?;
        let Type::Fun(accumulator, _) = &signature else {
            return Err(invalid());
        };
        let op = match mode {
            AxisMode::Reduce => LaneOp::Reduce { callback, item },
            AxisMode::InclusiveScan => LaneOp::Inclusive { callback, item },
            AxisMode::Fold | AxisMode::SeededScan => LaneOp::Seeded {
                callback,
                seed: seed.as_ref().ok_or_else(invalid)?,
                item,
                accumulator,
                scan: matches!(mode, AxisMode::SeededScan),
            },
        };
        let index = match axis_value {
            Some(written) => axis(written, input, span)?,
            None => last_axis(input, span)?,
        };
        match prepare_single_axis(input, index, op, eval, span)? {
            AxisPreparation::Complete(value) => {
                return Ok(NativeStep::Done(value));
            }
            AxisPreparation::Lanes(lanes) => AxisWork::Single(SingleAxisReduction {
                input: input.clone(),
                lanes,
                current: None,
                seed,
                mode,
            }),
        }
    };
    if let Some(pair) = state.next(eval, None, span)? {
        let fail = |why| error(span, why);
        let storage = if let Some(mut storage) = argument_storage {
            storage
                .grow(size_of::<AxisReductionPending>())
                .map_err(fail)?;
            storage
        } else {
            let bytes = type_heap_bytes(&signature)
                .map_err(fail)?
                .checked_add(size_of::<AxisReductionPending>())
                .ok_or_else(|| fail(resources::TRACKED_MEMORY_LIMIT))?;
            resources::reserve(bytes).map_err(fail)?
        };
        Box::new(AxisReductionPending {
            state,
            span,
            callback: callback.clone(),
            signature,
            stage: DyadicStage::Item { mark: None },
            _storage: storage,
        })
        .request(eval, pair)
    } else {
        Ok(NativeStep::Done(state.finish(span)?))
    }
}
