//! Verified adaptation of an ordered record to a native traversal.
use super::super::{call_args::CallArgs, ordered::prepare_ordered_traversal};
use super::{
    native_demand::{
        retain_native_signature, CallbackSignature, NativeFamily, NativePending, NativeRequest,
        NativeStep,
    },
    *,
};
use crate::{
    core::operation::{ContextForm, ContextKind, OrderedEffectCarrier},
    hir::executable::{equivalent_type, ContextSite, NominalStructureSite, OrderedTraversalSite},
    hir_eval::{
        resources,
        value::{record::RecordBuilder, Fun, OrderedCarrier},
    },
    types::NominalId,
};

pub(super) fn checked_adapter<'a>(
    program: &HirProgram,
    callable: &'a V,
    signature: &Type,
    span: Span,
) -> R<Option<(&'a Rc<Fun>, &'a Rc<OrderedCarrier>)>> {
    let V::Fun(fun) = callable else {
        return Ok(None);
    };
    let Function::OrderedCarrier(adapter) = &fun.code else {
        return Ok(None);
    };
    let invalid = || invariant(span, "invalid checked ordered callback adapter");
    let Type::Fun(input, output) = signature else {
        return Err(invalid());
    };
    let Some((owner, [payload])) = adapter.output.nominal_parts() else {
        return Err(invalid());
    };
    let kind = match program.ordered_effects.get(owner) {
        Some(OrderedEffectCarrier::Optional) => ContextKind::Optional,
        Some(OrderedEffectCarrier::Action) => ContextKind::Action,
        None => return Err(invalid()),
    };
    if fun.bound.is_some()
        || !equivalent_type(input, &adapter.input)
        || ContextKind::outer(output) != Some(kind)
        || !kind
            .parts(output)
            .is_some_and(|(item, _)| equivalent_type(item, payload))
    {
        return Err(invalid());
    }
    Ok(Some((fun, adapter)))
}

pub(super) fn prepare_adapter(
    eval: &mut Eval<'_>,
    (callback, argument): (&V, V),
    signature: &Type,
    span: Span,
) -> R<NativeStep> {
    let (fun, adapter) = checked_adapter(eval.p, callback, signature, span)?
        .ok_or_else(|| invariant(span, "missing checked ordered callback adapter"))?;
    eval.begin_native_application(fun, false, span)?;
    eval.record(Event::VmIndirectCall);
    let request = NativeRequest::checked(
        &adapter.callback,
        &adapter_signature(adapter),
        argument,
        span,
        eval.backend,
    )?;
    Ok(NativeStep::Call(
        request,
        NativePending::OrderedCarrier(adapter.clone(), span),
    ))
}

pub(super) fn adapter_signature(adapter: &OrderedCarrier) -> Type {
    Type::Fun(
        Box::new(adapter.input.clone()),
        Box::new(adapter.output.clone()),
    )
}

pub(super) struct OrderedRecordPending {
    builder: RecordBuilder,
    pending: Option<NativePending>,
    span: Span,
    _storage: resources::MemoryReservation,
}

impl OrderedRecordPending {
    pub(super) fn accept(
        mut self: Box<Self>,
        machine: &Machine<'_>,
        eval: &mut Eval<'_>,
        value: V,
    ) -> R<NativeStep> {
        match self
            .pending
            .take()
            .expect("active ordered traversal token")
            .accept(machine, eval, value)?
        {
            NativeStep::Call(request, pending) => {
                self.pending = Some(pending);
                Ok(NativeStep::Call(
                    request,
                    NativePending::OrderedRecord(self),
                ))
            }
            NativeStep::Done(value) => finish_record(self.builder, value, self.span),
        }
    }
}

fn finish_record(mut builder: RecordBuilder, value: V, span: Span) -> R<NativeStep> {
    builder.push(Ok(value), |why| error(span, why))?;
    let record = builder.finish(|why| error(span, why))?;
    Ok(NativeStep::Done(V::Record(record)))
}

pub(super) fn prepare(
    eval: &mut Eval<'_>,
    (operation, origin): (CoreOp, Option<ExprId>),
    (args, inputs): (CallArgs<V>, CallArgs<Type>),
    output: &Type,
    storage: Option<resources::MemoryReservation>,
    span: Span,
) -> R<NativeStep> {
    let invalid = || invariant(span, "invalid verified ordered native traversal");
    let Some((owner, [result])) = output.nominal_parts() else {
        return Err(invalid());
    };
    let mut refs = [output; 2];
    let refs = refs.get_mut(..inputs.len()).ok_or_else(invalid)?;
    for (reference, input) in refs.iter_mut().zip(inputs.iter()) {
        *reference = input;
    }
    let shape = OrderedTraversalSite::checked_signature(eval.p, (operation, owner), refs, output)
        .ok_or_else(invalid)?;
    let form = ContextForm::alias(operation).ok_or_else(invalid)?;
    let kind = match eval.p.ordered_effects.get(owner) {
        Some(OrderedEffectCarrier::Optional) => ContextKind::Optional,
        Some(OrderedEffectCarrier::Action) => ContextKind::Action,
        None => return Err(invalid()),
    };
    let prepared =
        prepare_ordered_traversal((form, kind, owner), args.into_vec(), &inputs, result, span)?;
    let builder = RecordBuilder::begin(1, std::iter::once("value"), |why| error(span, why))?;
    if kind == ContextKind::Action {
        let context = ContextSite::admit_ordered_action(
            eval.p,
            origin.ok_or_else(invalid)?,
            (operation, owner),
            &[&prepared.inputs[0], &prepared.inputs[1]],
            &prepared.output,
        )
        .ok_or_else(invalid)?;
        let mut action = eval.suspend_context(
            prepared.operation,
            Vec::from(prepared.arguments),
            &prepared.inputs,
            &prepared.output,
            span,
        )?;
        eval.install_context_owner(&mut action, context, span)?;
        return finish_record(builder, action, span);
    }
    let [callback, source] = prepared.arguments;
    let [signature, _] = prepared.inputs;
    let storage = retain_native_signature::<Type>(&signature, storage, span)?;
    let signature = CallbackSignature::retained(vec![signature], 0, storage, span)?;
    let step = super::traversal_demand::prepare_context_traversal(
        eval,
        (prepared.operation, shape),
        (callback, source),
        signature,
        span,
    )?;
    match step {
        NativeStep::Done(value) => finish_record(builder, value, span),
        NativeStep::Call(request, pending) => {
            let storage = resources::reserve_for::<OrderedRecordPending>(1)
                .map_err(|why| error(span, why))?;
            Ok(NativeStep::Call(
                request,
                NativePending::OrderedRecord(Box::new(OrderedRecordPending {
                    builder,
                    pending: Some(pending),
                    span,
                    _storage: storage,
                })),
            ))
        }
    }
}

impl Machine<'_> {
    pub(super) fn ordered_traversal_call(
        &mut self,
        eval: &mut Eval<'_>,
        (at, dest): (Pc, Reg),
        (callee, witness): (Callee, Option<&NominalId>),
        args: CallArgs<V>,
        mark: usize,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified ordered traversal");
        let (origin, operation, arity) = match (callee, witness) {
            (Callee::OrderedTraversal(site), None) => (site.origin, site.operation, site.arity()),
            (Callee::WitnessedContext(site), Some(_)) if site.form.collects() => {
                (site.origin, site.operation, site.arity())
            }
            _ => return Err(invalid()),
        };
        let node = eval.p.node(origin);
        let ExprKind::Call(target, operands) = &node.kind else {
            return Err(invalid());
        };
        let owner = match (target, witness) {
            (Target::OrderedContext(actual, owner), None)
            | (Target::Contextual(actual, _), Some(owner))
                if *actual == operation =>
            {
                owner
            }
            _ => return Err(invalid()),
        };
        if node.span != span || operands.len() != arity || args.len() != arity {
            return Err(invalid());
        }
        let env = self.active.env;
        let output = eval.type_at(&node.ty, env);
        if output
            .nominal_parts()
            .is_none_or(|(actual, _)| actual != owner)
        {
            return Err(invalid());
        }
        let inputs = CallArgs::from_exact(
            operands
                .iter()
                .map(|operand| eval.type_at(&eval.p.node(*operand).ty, env)),
        );
        if inputs
            .last()
            .is_some_and(|source| source.nominal_parts().is_some())
        {
            let (role, method, identity) =
                NominalStructureSite::live_selection(eval.p, operation, &inputs, &output)
                    .ok_or_else(invalid)?;
            let identity = identity.cloned();
            let (args, inputs) =
                super::captura::nominal_structure_args(args, inputs, identity, span)?;
            return self.transfer_authored_context_call(
                eval,
                (at, dest),
                (role, method, None),
                (args, inputs, output),
                mark,
                span,
            );
        }
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, callee)
            .filter(|owner| owner.resume == self.active.pc && owner.dest == dest)
            .ok_or_else(invalid)?;
        self.scopes.last_mut().ok_or_else(invalid)?.builtin = true;
        let step = prepare(
            eval,
            (operation, Some(origin)),
            (args, inputs),
            &output,
            None,
            span,
        )?;
        self.advance_native(
            eval,
            destination,
            NativeFamily::OrderedTraversal,
            step,
            None,
            span,
        )
    }
}
