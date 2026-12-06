//! Strict sequence bind schedules each callback on the shared VM return stack
//! and appends its returned sequence with the canonical output buffer policy.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::SeqBindSite,
    hir_eval::{
        combinators::OutputBuffer,
        resources::{self, SharedValues},
    },
};

pub(super) struct SeqBindPending {
    source: SharedValues<V>,
    output: OutputBuffer,
    callback: V,
    signature: Type,
    // Release the backing lease after the owned signature; the inline root
    // still belongs to the unchanged native return-envelope charge.
    signature_storage: Option<resources::MemoryReservation>,
    next: usize,
    span: Span,
}

impl SeqBindPending {
    fn step(mut self, eval: &mut Eval<'_>) -> R<NativeStep> {
        let Some(value) = self.source.get(self.next) else {
            return Ok(NativeStep::Done(self.output.finish()));
        };
        // The canonical combinator ticks once per requested source member,
        // before inspecting/applying its already-evaluated callback value.
        eval.tick(self.span)?;
        self.next += 1;
        if self.signature_storage.is_none() {
            // First real request, including native callbacks resolved inline.
            let bytes = super::super::type_heap_bytes(&self.signature)
                .map_err(|why| error(self.span, why))?;
            self.signature_storage =
                Some(resources::reserve(bytes).map_err(|why| error(self.span, why))?);
        }
        let request = NativeRequest::checked(
            &self.callback,
            &self.signature,
            value.clone(),
            self.span,
            eval.backend,
        )?;
        Ok(NativeStep::Call(request, NativePending::SeqBind(self)))
    }

    pub(super) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let V::Sequence(items) = value else {
            return Err(invariant(
                self.span,
                "sequence bind callback returned a nonsequence",
            ));
        };
        // Sharing this helper preserves collection-limit precedence, capacity
        // growth/leases and reserve-before-work order for every returned prefix.
        self.output.append(&items, eval, self.span)?;
        self.step(eval)
    }
}

impl Machine<'_> {
    pub(super) fn seq_bind_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: SeqBindSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == CoreOp::SeqBind && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified sequence bind origin"))?;
        let [callback, _] = call.operands() else {
            return Err(invariant(span, "verified sequence bind has no callback"));
        };
        let CallArgs::Binary([callback_value, V::Sequence(source)]) = args else {
            return Err(invariant(
                span,
                "verified sequence bind has no strict sequence",
            ));
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::SeqBind(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified sequence bind destination"))?;
        let signature = eval.type_at(&eval.p.node(*callback).ty, self.active.env);
        let next = prepare_seq_bind(eval, (callback_value, source), (signature, None), span)?;
        self.advance_native(eval, destination, NativeFamily::SeqBind, next, None, span)
    }
}

pub(super) fn prepare_seq_bind(
    eval: &mut Eval<'_>,
    (callback, source): (V, SharedValues<V>),
    (signature, signature_storage): (Type, Option<resources::MemoryReservation>),
    span: Span,
) -> R<NativeStep> {
    // Match the operation tick after both operands. The output grows only
    // after each callback and empty input leaves the callable untouched.
    eval.tick(span)?;
    eval.record(Event::VmOwnedSequenceBind);
    SeqBindPending {
        source,
        output: OutputBuffer::default(),
        callback,
        signature,
        signature_storage,
        next: 0,
        span,
    }
    .step(eval)
}

#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod tests;

#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod signature_storage_tests {
    use super::super::map_demand::signature_storage_tests::{large_tuple, with_eval, SPAN};
    use super::*;
    use crate::{hir_eval::function, RuntimeOptions};

    fn pending(signature: Type, source: SharedValues<V>) -> SeqBindPending {
        SeqBindPending {
            source,
            output: OutputBuffer::default(),
            callback: function(Function::Core(
                CoreOp::SequencePure,
                signature.clone(),
                None,
            )),
            signature,
            signature_storage: None,
            next: 0,
            span: SPAN,
        }
    }

    fn call(step: NativeStep) -> SeqBindPending {
        let NativeStep::Call(request, NativePending::SeqBind(pending)) = step else {
            panic!("expected the sequence's next bind callback")
        };
        drop(request);
        pending
    }

    #[test]
    fn sequence_bind_signature_backing_is_reserved_once_and_released_on_return_or_abandonment() {
        let (ty, value) = large_tuple();
        let signature = Type::Fun(Box::new(ty.clone()), Box::new(Type::Seq(Box::new(ty))));
        let bytes = super::super::super::type_heap_bytes(&signature).unwrap();
        let source: SharedValues<V> = vec![value.clone(), value.clone()].into();
        let returned = V::Sequence(vec![value].into());
        for abandon in [false, true] {
            with_eval(RuntimeOptions::default(), |eval, scope| {
                let pending = call(
                    pending(signature.clone(), source.clone())
                        .step(eval)
                        .map_err(Control::into_error)
                        .unwrap(),
                );
                assert_eq!(scope.tracked_live_bytes(), bytes);
                assert_eq!(scope.allocation_events().reservation_acquires, 1);
                if abandon {
                    let nested = resources::enter_profiled(RuntimeOptions::default()).unwrap();
                    drop(pending);
                    assert_eq!(nested.tracked_live_bytes(), 0);
                    assert_eq!(scope.tracked_live_bytes(), 0);
                } else {
                    let pending = call(
                        pending
                            .accept(eval, returned.clone())
                            .map_err(Control::into_error)
                            .unwrap(),
                    );
                    assert_eq!(
                        scope.allocation_events().reservation_acquires,
                        2,
                        "one signature and one output growth"
                    );
                    let NativeStep::Done(output) = pending
                        .accept(eval, returned.clone())
                        .map_err(Control::into_error)
                        .unwrap()
                    else {
                        panic!("the second callback return must finish binding")
                    };
                    assert!(
                        scope.tracked_live_bytes() < bytes,
                        "signature gone before publication"
                    );
                    drop(output);
                    assert_eq!(scope.tracked_live_bytes(), 0);
                }
            });
        }
    }

    #[test]
    fn sequence_bind_signature_backing_is_lazy_and_follows_the_canonical_item_tick() {
        let (ty, value) = large_tuple();
        let signature = Type::Fun(Box::new(ty.clone()), Box::new(Type::Seq(Box::new(ty))));
        let source: SharedValues<V> = vec![value].into();
        let mut options = RuntimeOptions::default();
        options.resources.max_memory = 1;
        for exhausted_work in [false, true] {
            with_eval(options, |eval, scope| {
                if exhausted_work {
                    eval.fuel.charge(eval.fuel.remaining()).unwrap();
                }
                let work = eval.fuel.remaining();
                let Err(Control::Fatal(error)) =
                    pending(signature.clone(), source.clone()).step(eval)
                else {
                    panic!("work or retained backing must fail before callback entry")
                };
                assert_eq!(error.structured().unwrap().primary, SPAN);
                assert!(error.message.contains(if exhausted_work {
                    "execution limit"
                } else {
                    "tracked runtime memory limit"
                }));
                assert_eq!(eval.fuel.remaining(), work.saturating_sub(1));
                assert_eq!(scope.allocation_events().reservation_acquires, 0);
                assert_eq!(scope.tracked_live_bytes(), 0);
            });
        }
        with_eval(options, |eval, scope| {
            let work = eval.fuel.remaining();
            let NativeStep::Done(output) = pending(signature, Vec::<V>::new().into())
                .step(eval)
                .map_err(Control::into_error)
                .unwrap()
            else {
                panic!("empty input must not retain a signature or request a callback")
            };
            assert_eq!(eval.fuel.remaining(), work);
            assert_eq!(scope.allocation_events().reservation_acquires, 0);
            assert_eq!(scope.tracked_live_bytes(), 0);
            drop(output);
        });
    }
}
