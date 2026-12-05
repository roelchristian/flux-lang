//! Inclusive sequence prefixes driven by checked VM callback returns.
use super::super::{call_args::CallArgs, type_heap_bytes};
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::InclusiveScanSite,
    hir_eval::resources::{self, SharedValues, ValueBuilder},
};

struct Scan {
    source: SharedValues<V>,
    output: ValueBuilder<V>,
    reducer: V,
    signature: Type,
    signature_storage: Option<resources::MemoryReservation>,
    next: usize,
    span: Span,
}

enum Stage {
    Prefix { element: V, frame_mark: usize },
    Element { frame_mark: Option<usize> },
}

pub(super) struct ScanPending {
    scan: Scan,
    stage: Stage,
}

impl Scan {
    fn append(mut self, eval: &mut Eval<'_>, accumulator: V) -> R<NativeStep> {
        let span = self.span;
        let failure = |why| error(span, why);
        self.output.push(Ok(accumulator.clone()), failure)?;
        let Some(element) = self.source.get(self.next) else {
            return Ok(NativeStep::Done(V::Sequence(
                self.output.finish().map_err(failure)?,
            )));
        };

        eval.charge_work(1, span)?;
        let element = element.clone();
        self.next += 1;
        if self.signature_storage.is_none() {
            let bytes = type_heap_bytes(&self.signature).map_err(failure)?;
            self.signature_storage = Some(resources::reserve(bytes).map_err(failure)?);
        }
        // HIR avoids materializing a partial for a checked scalar dyadic
        // reducer. The shared request keeps both application checkpoints.
        let (request, stage) = if let Some(request) = NativeRequest::checked_scalar_dyadic(
            &self.reducer,
            &self.signature,
            || [accumulator.clone(), element.clone()],
            span,
            eval.backend,
        )? {
            (request, Stage::Element { frame_mark: None })
        } else {
            let request = NativeRequest::checked(
                &self.reducer,
                &self.signature,
                accumulator,
                span,
                eval.backend,
            )?;
            let stage = Stage::Prefix {
                element,
                frame_mark: eval.frames.len(),
            };
            (request, stage)
        };
        Ok(NativeStep::Call(
            request,
            NativePending::InclusiveScan(ScanPending { scan: self, stage }),
        ))
    }
}

impl ScanPending {
    pub(super) fn accept(self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let Self { scan, stage } = self;
        let Type::Fun(_, residual) = &scan.signature else {
            return Err(invariant(
                scan.span,
                "inclusive scan lost its reducer signature",
            ));
        };
        match stage {
            Stage::Prefix {
                element,
                frame_mark,
            } => {
                let request =
                    NativeRequest::checked(&value, residual, element, scan.span, eval.backend)?;
                Ok(NativeStep::Call(
                    request,
                    NativePending::InclusiveScan(Self {
                        scan,
                        stage: Stage::Element {
                            frame_mark: Some(frame_mark),
                        },
                    }),
                ))
            }
            Stage::Element { frame_mark } => {
                if let Some(mark) = frame_mark {
                    let Type::Fun(_, item) = residual.as_ref() else {
                        return Err(invariant(scan.span, "inclusive scan lost its result type"));
                    };
                    // A residual closure may retain frames from the first
                    // application until the second application has settled.
                    eval.finish_checked_frame_scope(mark, &value, item);
                }
                scan.append(eval, value)
            }
        }
    }
}

impl Machine<'_> {
    pub(super) fn inclusive_scan_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: InclusiveScanSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == CoreOp::InclusiveScan && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified inclusive scan origin"))?;
        let CallArgs::Binary([reducer, V::Sequence(source)]) = args else {
            return Err(invariant(span, "verified inclusive scan lost its operands"));
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::InclusiveScan(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified inclusive scan destination"))?;

        eval.tick(span)?;
        eval.record(Event::VmOwnedInclusiveScan);
        let next = if source.len() <= 1 {
            // Even zero elements have the canonical cancellation checkpoint.
            eval.charge_work(source.len(), span)?;
            NativeStep::Done(V::Sequence(source))
        } else {
            let Type::Seq(item) = eval.type_at(call.result(), self.active.env) else {
                return Err(invariant(
                    span,
                    "verified inclusive scan lost its sequence type",
                ));
            };
            let output = ValueBuilder::try_slots(source.len()).map_err(|why| error(span, why))?;
            eval.charge_work(1, span)?;
            let first = source[0].clone();
            let signature = Type::Fun(item.clone(), Box::new(Type::Fun(item.clone(), item)));
            Scan {
                source,
                output,
                reducer,
                signature,
                signature_storage: None,
                next: 1,
                span,
            }
            .append(eval, first)?
        };
        self.advance_native(
            eval,
            destination,
            NativeFamily::InclusiveScan,
            next,
            None,
            span,
        )
    }
}

#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod tests;
