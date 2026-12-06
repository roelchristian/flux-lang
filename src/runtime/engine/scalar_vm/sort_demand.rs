//! Stable sequence/table sorting with selectors scheduled by the VM. Keep
//! the canonical row/key reservation, selector order and shared permutation.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::SortSite,
    hir_eval::{
        ordering,
        resources::{self, SharedValues, TrackedVec},
        value::{collection, wrap_shared, Collection},
    },
};

pub(super) struct SortPending {
    source: Collection,
    pairs: TrackedVec<(V, V)>,
    selector: V,
    signature: Type,
    // Header bytes belong to NativeReturn; only the owned Type backing is
    // reserved here, lazily after canonical pair/row admission.
    signature_storage: Option<resources::MemoryReservation>,
    next: usize,
    awaiting: Option<V>,
    descending: bool,
    span: Span,
}

/// The native ordering cursor does not choose an executable return family.
/// Eager sorts and deferred query stages attach their own exact destination.
pub(super) enum SortStep {
    Done(V),
    Call(NativeRequest, SortPending),
}

pub(super) fn sort_step(step: SortStep) -> NativeStep {
    match step {
        SortStep::Done(value) => NativeStep::Done(value),
        SortStep::Call(request, pending) => NativeStep::Call(request, NativePending::Sort(pending)),
    }
}

/// Start after the owning source protocol has charged the operation once.
/// Preserve projection specialization and the canonical full row/key reserve.
pub(super) fn start_sort(
    eval: &mut Eval<'_>,
    selector: V,
    signature: Type,
    source: V,
    descending: bool,
    span: Span,
) -> R<SortStep> {
    start_row_sort(eval, selector, (signature, None), source, descending, span)
}

fn start_row_sort(
    eval: &mut Eval<'_>,
    selector: V,
    (signature, signature_storage): (Type, Option<resources::MemoryReservation>),
    source: V,
    descending: bool,
    span: Span,
) -> R<SortStep> {
    let source = collection(source, span)?;
    if let Collection::Table(table) = &source {
        if let Some(result) =
            super::super::projected_sort::try_table(eval, &selector, table, descending, span)
        {
            return result.map(SortStep::Done);
        }
    }
    let pairs = TrackedVec::try_with_capacity(source.len()).map_err(|why| error(span, why))?;
    SortPending {
        source,
        pairs,
        selector,
        signature,
        signature_storage,
        next: 0,
        awaiting: None,
        descending,
        span,
    }
    .step(eval)
}

impl SortPending {
    fn step(mut self, eval: &mut Eval<'_>) -> R<SortStep> {
        if self.next == self.source.len() {
            let indices = ordering::permutation(
                &self.pairs,
                |pair| &pair.0,
                self.descending,
                eval,
                self.span,
            )?;
            let output = SharedValues::try_collect(
                self.pairs.len(),
                self.span,
                indices.iter().map(|&index| Ok(self.pairs[index].1.clone())),
            )?;
            return Ok(SortStep::Done(wrap_shared(
                output,
                self.source.schema().cloned(),
            )));
        }
        let value = self
            .source
            .get_tracked(self.next, self.span)?
            .ok_or_else(|| invariant(self.span, "checked sort source lost a row"))?;
        self.next += 1;
        if self.signature_storage.is_none() {
            // First real request, including native callbacks resolved inline.
            let bytes = super::super::type_heap_bytes(&self.signature)
                .map_err(|why| error(self.span, why))?;
            self.signature_storage =
                Some(resources::reserve(bytes).map_err(|why| error(self.span, why))?);
        }
        let request = NativeRequest::checked(
            &self.selector,
            &self.signature,
            value.clone(),
            self.span,
            eval.backend,
        )?;
        self.awaiting = Some(value);
        Ok(SortStep::Call(request, self))
    }

    pub(super) fn accept(mut self, eval: &mut Eval<'_>, key: V) -> R<SortStep> {
        let value = self
            .awaiting
            .take()
            .ok_or_else(|| invariant(self.span, "sort continuation has no pending row"))?;
        self.pairs
            .try_push((key, value))
            .map_err(|why| error(self.span, why))?;
        self.step(eval)
    }
}

pub(super) struct GradePending {
    source: SharedValues<V>,
    keys: TrackedVec<V>,
    selector: V,
    signature: Type,
    signature_storage: Option<resources::MemoryReservation>,
    span: Span,
}

impl GradePending {
    fn step(mut self, eval: &mut Eval<'_>) -> R<NativeStep> {
        let Some(value) = self.source.get(self.keys.len()) else {
            return crate::hir_eval::array::sequence::finish_grade(self.keys, eval, self.span)
                .map(NativeStep::Done);
        };
        if self.signature_storage.is_none() {
            let failure = |why| error(self.span, why);
            let bytes = super::super::type_heap_bytes(&self.signature).map_err(failure)?;
            self.signature_storage = Some(resources::reserve(bytes).map_err(failure)?);
        }
        let request = NativeRequest::checked(
            &self.selector,
            &self.signature,
            value.clone(),
            self.span,
            eval.backend,
        )?;
        Ok(NativeStep::Call(request, NativePending::Grade(self)))
    }

    pub(super) fn accept(mut self, eval: &mut Eval<'_>, key: V) -> R<NativeStep> {
        self.keys
            .try_push(key)
            .map_err(|why| error(self.span, why))?;
        self.step(eval)
    }
}

impl Machine<'_> {
    pub(super) fn sort_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: SortSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified stable sort origin"))?;
        let [selector, _] = call.operands() else {
            return Err(invariant(span, "verified sort has no selector operand"));
        };
        let CallArgs::Binary([selector_value, source]) = args else {
            return Err(invariant(span, "verified sort lost its operands"));
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Sort(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified stable sort destination"))?;
        let signature = eval.type_at(&eval.p.node(*selector).ty, self.active.env);
        let (family, next) = prepare_sort(
            eval,
            site.operation,
            (selector_value, source),
            (signature, None),
            span,
        )?;
        self.advance_native(eval, destination, family, next, None, span)
    }
}

pub(super) fn prepare_sort(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    (selector, source): (V, V),
    (signature, signature_storage): (Type, Option<resources::MemoryReservation>),
    span: Span,
) -> R<(NativeFamily, NativeStep)> {
    // Charge before collection admission and the canonical row/key reserve.
    // An empty collection never applies its selector.
    eval.tick(span)?;
    if operation == CoreOp::ArrayGrade {
        let V::Sequence(source) = source else {
            return Err(invariant(span, "verified grade lost its sequence"));
        };
        let keys = TrackedVec::try_with_capacity(source.len()).map_err(|why| error(span, why))?;
        let next = GradePending {
            source,
            keys,
            selector,
            signature,
            signature_storage,
            span,
        }
        .step(eval)?;
        return Ok((NativeFamily::Grade, next));
    }
    eval.record(Event::VmOwnedSort);
    let descending = operation == CoreOp::SortDesc;
    let next = sort_step(start_row_sort(
        eval,
        selector,
        (signature, signature_storage),
        source,
        descending,
        span,
    )?);
    Ok((NativeFamily::Sort, next))
}

#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod signature_storage_tests {
    use super::super::map_demand::signature_storage_tests::{large_tuple, with_eval, SPAN};
    use super::*;
    use crate::{
        hir_eval::{function, Domain, Exact},
        types::Prim,
        RuntimeOptions,
    };
    use std::mem::size_of;

    fn call(step: SortStep) -> SortPending {
        let SortStep::Call(request, pending) = step else {
            panic!("expected the sort's next selector")
        };
        drop(request);
        pending
    }

    #[test]
    fn sort_signature_backing_is_reserved_once_and_released_on_return_or_abandonment() {
        let (ty, value) = large_tuple();
        let signature = Type::Fun(Box::new(ty), Box::new(Type::Prim(Prim::Z)));
        let bytes = super::super::super::type_heap_bytes(&signature).unwrap();
        let source = V::Sequence(vec![value.clone(), value.clone()].into());
        let key = V::Exact(Exact::integer(7, Domain::Integer));
        for abandon in [false, true] {
            with_eval(RuntimeOptions::default(), |eval, scope| {
                let pending = call(
                    start_sort(
                        eval,
                        function(Function::Projection("1".into(), None)),
                        signature.clone(),
                        source.clone(),
                        false,
                        SPAN,
                    )
                    .map_err(Control::into_error)
                    .unwrap(),
                );
                let pair_bytes = 2 * size_of::<(V, V)>();
                assert_eq!(scope.tracked_live_bytes(), pair_bytes + bytes);
                assert_eq!(scope.allocation_events().reservation_acquires, 2);
                if abandon {
                    let nested = resources::enter_profiled(RuntimeOptions::default()).unwrap();
                    drop(pending);
                    assert_eq!(nested.tracked_live_bytes(), 0);
                    assert_eq!(scope.tracked_live_bytes(), 0);
                } else {
                    let cumulative = scope.tracked_memory().1;
                    let pending = call(
                        pending
                            .accept(eval, key.clone())
                            .map_err(Control::into_error)
                            .unwrap(),
                    );
                    assert_eq!(
                        scope.tracked_memory().1,
                        cumulative,
                        "no per-row reservation"
                    );
                    let SortStep::Done(output) = pending
                        .accept(eval, key.clone())
                        .map_err(Control::into_error)
                        .unwrap()
                    else {
                        panic!("the second selector return must finish sorting")
                    };
                    assert_eq!(
                        scope.tracked_live_bytes(),
                        2 * size_of::<V>(),
                        "only the published output remains"
                    );
                    drop(output);
                    assert_eq!(scope.tracked_live_bytes(), 0);
                }
            });
        }
    }

    #[test]
    fn sort_signature_backing_is_lazy_and_fails_after_full_pair_admission() {
        let (ty, value) = large_tuple();
        let signature = Type::Fun(Box::new(ty), Box::new(Type::Prim(Prim::Z)));
        let bytes = super::super::super::type_heap_bytes(&signature).unwrap();
        let source = V::Sequence(vec![value.clone(), value].into());
        let mut options = RuntimeOptions::default();
        options.resources.max_memory = 2 * size_of::<(V, V)>() + bytes - 1;
        with_eval(options, |eval, scope| {
            let Err(Control::Fatal(error)) = start_sort(
                eval,
                function(Function::Projection("1".into(), None)),
                signature.clone(),
                source,
                false,
                SPAN,
            ) else {
                panic!("retained signature backing must exceed this budget before selector entry")
            };
            assert_eq!(error.structured().unwrap().primary, SPAN);
            assert!(error.message.contains("tracked runtime memory limit"));
            assert_eq!(
                scope.allocation_events().reservation_acquires,
                1,
                "only pair slots were admitted"
            );
            assert_eq!(scope.tracked_live_bytes(), 0);
        });
        options.resources.max_memory = 1;
        with_eval(options, |eval, scope| {
            let SortStep::Done(output) = start_sort(
                eval,
                function(Function::Projection("1".into(), None)),
                signature,
                V::Sequence(Vec::<V>::new().into()),
                false,
                SPAN,
            )
            .map_err(Control::into_error)
            .unwrap() else {
                panic!("empty input must not retain or apply the selector signature")
            };
            assert_eq!(scope.allocation_events().reservation_acquires, 0);
            assert_eq!(scope.tracked_live_bytes(), 0);
            drop(output);
        });
    }
}
