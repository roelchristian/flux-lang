//! Checked mapping with the ordinary shared VM callback scheduler. Collection
//! maps reserve their full output; Optional/Result maps have one or no demand.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::{MapSite, WindowMapSite},
    hir_eval::{
        array::sequence,
        combinators::Partial,
        resources::{self, SharedValues, ValueBuilder},
        value::{collection, Collection},
        Failure,
    },
};

enum MapSource {
    Dense(Rc<crate::hir_eval::array::Dense>),
    Collection(Collection),
    Dictionary(SharedValues<(V, V)>),
}

pub(super) enum WindowInput {
    Builtin(V),
    Slices(V, V),
}

impl MapSource {
    fn len(&self) -> usize {
        match self {
            Self::Dense(source) => source.len(),
            Self::Collection(source) => source.len(),
            Self::Dictionary(source) => source.len(),
        }
    }

    fn get_tracked(&self, index: usize, span: Span) -> R<Option<V>> {
        match self {
            Self::Dense(source) => Ok(source.get(index)),
            Self::Collection(source) => source.get_tracked(index, span),
            Self::Dictionary(source) => Ok(source.get(index).map(|(_, value)| value.clone())),
        }
    }
}

enum MapOutput {
    Dense(Vec<V>, resources::MemoryReservation),
    Sequence(ValueBuilder<V>),
    Dictionary(ValueBuilder<(V, V)>),
}

pub(super) struct CollectionMapPending {
    source: MapSource,
    output: MapOutput,
    callback: V,
    signature: Type,
    // The fixed return envelope covers the inline Type, not its owned tree.
    // Keep its backing charged until after the signature itself is dropped.
    signature_storage: Option<resources::MemoryReservation>,
    _application: Option<resources::MemoryReservation>,
    next: usize,
    span: Span,
}

pub(super) enum MapPending {
    Collection(CollectionMapPending),
    ResultError {
        failure: Rc<Failure>,
        callback: V,
        _application: Option<resources::MemoryReservation>,
    },
    Partial {
        context: Partial,
        source: V,
        callback: V,
        _application: Option<resources::MemoryReservation>,
    },
}

impl MapPending {
    pub(super) fn accept(self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        match self {
            Self::Collection(pending) => pending.accept(eval, value),
            Self::ResultError {
                mut failure,
                callback,
                _application,
            } => {
                Rc::make_mut(&mut failure).payload = Rc::new(value);
                drop(callback);
                Ok(NativeStep::Done(V::Outcome(Err(failure))))
            }

            Self::Partial {
                context,
                source,
                callback,
                _application,
            } => {
                // Canonical partial mapping retains both original operands
                // until callback cleanup and result wrapping have finished.
                let value = context.close(value);
                drop((source, callback));
                Ok(NativeStep::Done(value))
            }
        }
    }
}

impl CollectionMapPending {
    fn step(mut self, backend: ExecutionBackend) -> R<NativeStep> {
        if self.next == self.source.len() {
            let finish = |why| error(self.span, why);
            return match self.output {
                MapOutput::Sequence(output) => output.finish().map(V::Sequence).map_err(finish),
                MapOutput::Dictionary(output) => output.finish().map(V::Dict).map_err(finish),
                MapOutput::Dense(cells, reservation) => {
                    let MapSource::Dense(source) = &self.source else {
                        return Err(invariant(
                            self.span,
                            "dense map lost its checked source shape",
                        ));
                    };
                    source.pack_mapped_values(cells, reservation, self.span)
                }
            }
            .map(NativeStep::Done);
        }
        let argument = self
            .source
            .get_tracked(self.next, self.span)?
            .ok_or_else(|| invariant(self.span, "checked map collection lost its item"))?;
        self.next += 1;
        if self.signature_storage.is_none() {
            // A real request owns this backing even when the shared ABI can
            // resolve its native callback immediately. Only cursor-Done paths
            // before any request remain ephemeral and uncharged.
            let bytes = super::super::type_heap_bytes(&self.signature)
                .map_err(|why| error(self.span, why))?;
            self.signature_storage =
                Some(resources::reserve(bytes).map_err(|why| error(self.span, why))?);
        }
        let request = NativeRequest::checked(
            &self.callback,
            &self.signature,
            argument,
            self.span,
            backend,
        )?;
        Ok(NativeStep::Call(
            request,
            NativePending::Map(MapPending::Collection(self)),
        ))
    }

    fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        match &mut self.output {
            MapOutput::Dense(cells, _) => cells.push(value),
            MapOutput::Sequence(output) => output.push(Ok(value), |why| error(self.span, why))?,
            MapOutput::Dictionary(output) => {
                let MapSource::Dictionary(source) = &self.source else {
                    return Err(invariant(self.span, "dictionary map lost its source keys"));
                };
                let key = source[self.next - 1].0.clone();
                output.push(Ok((key, value)), |why| error(self.span, why))?;
            }
        }
        self.step(eval.backend)
    }
}

#[derive(Clone, Copy)]
enum MapCarrier {
    Dense,
    Sequence,
    Table,
    Dictionary,
    Partial(Partial),
    ResultError,
}

impl Machine<'_> {
    fn authored_map(
        &mut self,
        eval: &mut Eval<'_>,
        (at, dest): (Pc, Reg),
        (site, method): (MapSite, crate::resolve::SymbolId),
        args: CallArgs<V>,
        mut mark: usize,
        span: Span,
    ) -> R<()> {
        use crate::hir::executable::{map_signature, nominal_map};
        let invalid = || invariant(span, "invalid verified authored map method");
        let node = eval.p.node(site.origin);
        let ExprKind::Call(_, operands) = &node.kind else {
            return Err(invalid());
        };
        let [callback, input] = operands.as_slice() else {
            return Err(invalid());
        };
        let callback = eval.type_at(&eval.p.node(*callback).ty, self.active.env);
        let input = eval.type_at(&eval.p.node(*input).ty, self.active.env);
        let output = eval.type_at(&node.ty, self.active.env);
        if !nominal_map(eval.p, method, &callback, &input, &output) {
            return Err(invalid());
        }
        let callable = eval.load(0, method, span)?;
        let signature = map_signature(&callback, &input, &output);
        let (function, bound) = captura::checked_user_callable(
            self.image,
            eval.p,
            eval.callable_descriptors.as_deref(),
            &callable,
            &signature,
            span,
        )?;
        if bound != 0
            || site.method.is_some_and(|(_, target)| function != target)
            || self.image.declaration(eval.p, function).map(|d| d.symbol) != Some(method)
        {
            return Err(invalid());
        }
        self.preflight_inherited_callable(eval, function, &callable, span)?;
        let frame_free = self.call_result_frame_free(eval, dest);
        self.prepare_return_instance(eval, at, function, span)?;
        let pending = eval.prepare_apply(
            callable,
            args,
            Some(CallArgs::Binary([callback, input])),
            Some(output),
            span,
            Some(&mut mark),
        )?;
        let (body, env, guarded, shape) = match pending {
            Evaluation::Next(body, env) => (body, env, false, None),
            Evaluation::Guarded(body, env) => (body, env, true, None),
            Evaluation::ShapeReturn(body, env, guard) => (body, env, false, Some(guard)),
            _ => return Err(invalid()),
        };
        if self.image.body(body) != Some(function) {
            return Err(invalid());
        }
        eval.record(Event::VmContextualMapSelection);
        eval.record(Event::VmDirectCall);
        self.enter_checked_call(
            eval,
            function,
            env,
            at,
            (mark, guarded, frame_free, shape),
            span,
        )
    }

    pub(super) fn map_operation(
        &mut self,
        eval: &mut Eval<'_>,
        (at, dest): (Pc, Reg),
        site: MapSite,
        args: CallArgs<V>,
        mark: usize,
        span: Span,
    ) -> R<()> {
        use super::super::evidence::ContextualMethod;
        use crate::core::operation::ContextMethod;
        use crate::hir::executable::equivalent_type;
        let invalid = || invariant(span, "invalid verified map source or constructor witness");
        let node = eval.p.node(site.origin);
        if node.span != span {
            return Err(invalid());
        }
        let (operands, selected) = match (&node.kind, site.head) {
            (
                ExprKind::Call(
                    Target::Builtin(
                        operation @ (CoreOp::Map
                        | CoreOp::ArrayMap
                        | CoreOp::OptMap
                        | CoreOp::ResMap
                        | CoreOp::ResMapErr),
                    ),
                    operands,
                ),
                None,
            ) => (operands, *operation),
            (ExprKind::Call(Target::NominalContext(ContextMethod::Map, method), _), None)
                if site.method.is_some_and(|(checked, _)| checked == *method) =>
            {
                return self.authored_map(eval, (at, dest), (site, *method), args, mark, span);
            }
            (ExprKind::Call(Target::Contextual(CoreOp::Map, head), operands), Some(checked))
                if *head == checked =>
            {
                match eval.contextual_method(CoreOp::Map, checked, self.active.env) {
                    Some(ContextualMethod::Native(
                        operation @ (CoreOp::Map
                        | CoreOp::OptMap
                        | CoreOp::ResMap
                        | CoreOp::ActionMap),
                    )) => (operands, operation),
                    Some(ContextualMethod::Source(method)) if site.nominal_witness => {
                        return self.authored_map(
                            eval,
                            (at, dest),
                            (site, method),
                            args,
                            mark,
                            span,
                        );
                    }
                    _ => return Err(invalid()),
                }
            }
            _ => return Err(invalid()),
        };
        self.scopes.last_mut().ok_or_else(invalid)?.builtin = true;
        let [callback, input] = operands.as_slice() else {
            return Err(invariant(span, "verified map has no callback operand"));
        };
        let CallArgs::Binary([callback_value, source]) = args else {
            return Err(invariant(span, "verified map lost its operands"));
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Map(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified collection map destination"))?;
        let signature = eval.type_at(&eval.p.node(*callback).ty, self.active.env);
        let input_type = eval.type_at(&eval.p.node(*input).ty, self.active.env);
        let output_type = eval.type_at(&node.ty, self.active.env);
        let Type::Fun(from, to) = &signature else {
            return Err(invalid());
        };
        if selected == CoreOp::ActionMap {
            let (Type::Action(item), Type::Action(mapped)) = (&input_type, &output_type) else {
                return Err(invalid());
            };
            if site.head.is_none() || !equivalent_type(from, item) || !equivalent_type(to, mapped) {
                return Err(invalid());
            }
            eval.record(Event::VmContextualMapSelection);
            let mut value = eval.suspend_context(
                selected,
                vec![callback_value, source],
                &[signature, input_type],
                &output_type,
                span,
            )?;
            super::super::contexts::own_context(
                &mut value,
                crate::hir::executable::ContextSite::action_functor(site.origin),
                span,
            )?;
            eval.record(Event::VmContextActionConstructed);
            return self.put(destination.dest, value, span);
        }
        if site.head.is_some() {
            eval.record(Event::VmContextualMapSelection);
        }
        let next = Self::prepare_eager_map(
            eval,
            selected,
            (callback_value, source),
            (signature, input_type, output_type),
            None,
            span,
        )?;
        self.advance_native(eval, destination, NativeFamily::Map, next, None, span)
    }

    pub(super) fn window_map_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: WindowMapSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::WindowMap(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified window map destination"))?;
        let node = eval.p.node(site.origin);
        let ExprKind::Call(_, operands) = &node.kind else {
            return Err(invariant(span, "invalid verified window map origin"));
        };
        let [.., callback, input] = operands.as_slice() else {
            return Err(invariant(span, "invalid verified window map operands"));
        };
        let signature = eval.type_at(&eval.p.node(*callback).ty, self.active.env);
        let input_type = eval.type_at(&eval.p.node(*input).ty, self.active.env);
        let output = eval.type_at(&node.ty, self.active.env);
        let (callback, windows) =
            match Self::stage_windows(eval, site.operation, args.into_vec(), &output, span)? {
                WindowInput::Builtin(value) => return self.put(dest, value, span),
                WindowInput::Slices(callback, windows) => (callback, windows),
            };
        let next = Self::prepare_eager_map(
            eval,
            CoreOp::Map,
            (callback, windows),
            (signature, Type::Seq(Box::new(input_type)), output),
            None,
            span,
        )?;
        self.advance_native(eval, destination, NativeFamily::Map, next, None, span)
    }

    pub(super) fn stage_windows(
        eval: &mut Eval<'_>,
        operation: CoreOp,
        args: Vec<V>,
        output: &Type,
        span: Span,
    ) -> R<WindowInput> {
        eval.tick(span)?;
        let (callback, windows) = sequence::stage_window_map(operation, args, eval, span)?;
        if let Some(mapped) = sequence::try_map_staged(&callback, &windows, output, eval, span) {
            return mapped.map(WindowInput::Builtin);
        }
        Ok(WindowInput::Slices(callback, windows))
    }

    pub(super) fn prepare_eager_map(
        eval: &mut Eval<'_>,
        selected: CoreOp,
        (callback_value, source): (V, V),
        (signature, input_type, output_type): (Type, Type, Type),
        application: Option<resources::MemoryReservation>,
        span: Span,
    ) -> R<NativeStep> {
        use crate::hir::executable::equivalent_type;
        let invalid = || invariant(span, "invalid verified eager map signature");
        let Type::Fun(from, to) = &signature else {
            return Err(invalid());
        };
        let operation = match (selected, &input_type) {
            (CoreOp::Map, Type::Optional(_)) => CoreOp::OptMap,
            (CoreOp::Map, Type::Result(..)) => CoreOp::ResMap,
            _ => selected,
        };
        let (carrier, expected_input, expected_output): (MapCarrier, &Type, &Type) =
            match (operation, &input_type, &output_type) {
                (CoreOp::Map | CoreOp::ArrayMap, input, output)
                    if input.array_element().is_some() && output.array_element().is_some() =>
                {
                    (
                        MapCarrier::Dense,
                        input.array_element().unwrap(),
                        output.array_element().unwrap(),
                    )
                }
                (CoreOp::Map, Type::Seq(input), Type::Seq(output)) => {
                    (MapCarrier::Sequence, input, output)
                }
                (CoreOp::Map, Type::Table(input), Type::Seq(output)) => {
                    (MapCarrier::Table, input, output)
                }
                (CoreOp::Map, Type::Dict(key, input), Type::Dict(output_key, output))
                    if equivalent_type(key, output_key) =>
                {
                    (MapCarrier::Dictionary, input, output)
                }
                (CoreOp::OptMap, Type::Optional(input), Type::Optional(output)) => {
                    (MapCarrier::Partial(Partial::Option), input, output)
                }
                (
                    CoreOp::ResMap,
                    Type::Result(input, error),
                    Type::Result(output, output_error),
                ) if equivalent_type(error, output_error) => {
                    (MapCarrier::Partial(Partial::Result), input, output)
                }
                (CoreOp::ResMapErr, Type::Result(ok, input), Type::Result(output_ok, output))
                    if equivalent_type(ok, output_ok) =>
                {
                    (MapCarrier::ResultError, input, output)
                }
                _ => return Err(invalid()),
            };
        if !equivalent_type(from, expected_input) || !equivalent_type(to, expected_output) {
            return Err(invalid());
        }
        // Enter the operation after its operands. The dense kernel also
        // charges its own entry before allocation or the first callback.
        // An empty partial context
        // preserves its exact original failure/absence without a callback.
        eval.tick(span)?;
        if matches!(carrier, MapCarrier::Dense) {
            eval.tick(span)?;
        }
        eval.record(Event::VmOwnedMap);
        let (source, output) = match (carrier, source) {
            (MapCarrier::Partial(context), source) => {
                let next = match context.open(&source, span)? {
                    Err(stopped) => NativeStep::Done(stopped),
                    Ok(argument) => NativeStep::Call(
                        NativeRequest::checked(
                            &callback_value,
                            &signature,
                            argument.clone(),
                            span,
                            eval.backend,
                        )?,
                        NativePending::Map(MapPending::Partial {
                            context,
                            source: source.clone(),
                            callback: callback_value,
                            _application: application,
                        }),
                    ),
                };
                return Ok(next);
            }
            (MapCarrier::ResultError, V::Outcome(result)) => {
                let next = match result {
                    Ok(value) => NativeStep::Done(V::Outcome(Ok(value))),
                    Err(failure) => NativeStep::Call(
                        NativeRequest::checked(
                            &callback_value,
                            &signature,
                            failure.payload.as_ref().clone(),
                            span,
                            eval.backend,
                        )?,
                        NativePending::Map(MapPending::ResultError {
                            failure,
                            callback: callback_value,
                            _application: application,
                        }),
                    ),
                };
                return Ok(next);
            }
            (MapCarrier::Dense, array @ V::Dense(_)) => {
                if let Some(packed) = crate::hir_eval::array::packed::mapped(
                    &array,
                    &callback_value,
                    (from, &output_type),
                    eval,
                    span,
                ) {
                    return packed.map(NativeStep::Done);
                }
                let V::Dense(source) = array else {
                    unreachable!()
                };
                let width = source.len();
                let reservation =
                    resources::reserve_for::<V>(width).map_err(|why| error(span, why))?;
                (
                    MapSource::Dense(source),
                    MapOutput::Dense(Vec::with_capacity(width), reservation),
                )
            }
            (MapCarrier::Dictionary, V::Dict(source)) => {
                let output =
                    ValueBuilder::try_slots(source.len()).map_err(|why| error(span, why))?;
                (MapSource::Dictionary(source), MapOutput::Dictionary(output))
            }
            (MapCarrier::Sequence, source @ V::Sequence(_))
            | (MapCarrier::Table, source @ V::Table(_)) => {
                let source = collection(source, span)?;
                let output =
                    ValueBuilder::try_slots(source.len()).map_err(|why| error(span, why))?;
                (MapSource::Collection(source), MapOutput::Sequence(output))
            }
            _ => return Err(invalid()),
        };
        CollectionMapPending {
            source,
            output,
            callback: callback_value,
            signature,
            signature_storage: None,
            _application: application,
            next: 0,
            span,
        }
        .step(eval.backend)
    }
}

#[cfg(all(test, not(feature = "vm-only-qualification")))]
pub(super) mod signature_storage_tests {
    use super::*;
    use crate::{
        hir_eval::{function, Domain, Exact},
        types::Prim,
        RuntimeOptions,
    };
    use std::mem::size_of;

    pub(in super::super) const SPAN: Span = Span::new(17, 29);

    pub(in super::super) fn large_tuple() -> (Type, V) {
        let ty = Type::Tuple(vec![Type::Prim(Prim::Z); 64]);
        let value = V::Tuple(vec![V::Exact(Exact::integer(7, Domain::Integer)); 64].into());
        (ty, value)
    }

    pub(in super::super) fn with_eval<T>(
        options: RuntimeOptions,
        run: impl FnOnce(&mut Eval<'_>, &resources::Scope) -> T,
    ) -> T {
        let syntax = crate::parser::parse("! =>\n    0n\n").unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let program = prepared.hir();
        let scope = resources::enter_profiled(options).unwrap();
        let anchor = 0u8;
        let mut input = crate::FsInput;
        let mut stdin = std::io::empty();
        let mut output = Vec::new();
        let mut eval = Eval {
            native_stack_anchor: &anchor,
            p: program,
            frames: super::super::super::frames::FrameArena::new(),
            lexical_slots: program.lexical_slots().unwrap(),
            callable_descriptors: program.callable_descriptors(),
            input: &mut input,
            capabilities: crate::HostCapabilities::NONE,
            stdin: &mut stdin,
            args: &[],
            output: &mut output,
            fuel: scope.work(),
            depth: 0,
            max_depth: options.resources.max_depth,
            effects: 0,
            suppress_dag: false,
            execution_metrics: None,
            #[cfg(feature = "backend-audit")]
            reference_audit: None,
            executable: None,
            backend: ExecutionBackend::Vm,
            vm_startup_active: false,
            controlled: false,
            numerical_metrics: None,
            resource_watermarks: None,
        };
        run(&mut eval, &scope)
    }

    fn pending(signature: Type, source: SharedValues<V>) -> R<CollectionMapPending> {
        let output = ValueBuilder::try_slots(source.len()).map_err(|why| error(SPAN, why))?;
        Ok(CollectionMapPending {
            source: MapSource::Collection(Collection::Sequence(source)),
            output: MapOutput::Sequence(output),
            callback: function(Function::Identity),
            signature,
            signature_storage: None,
            _application: None,
            next: 0,
            span: SPAN,
        })
    }

    fn call(step: NativeStep) -> CollectionMapPending {
        let NativeStep::Call(request, NativePending::Map(MapPending::Collection(pending))) = step
        else {
            panic!("expected the collection's next callback")
        };
        drop(request);
        pending
    }

    #[test]
    fn map_signature_backing_is_reserved_once_and_released_on_return_or_abandonment() {
        let (ty, value) = large_tuple();
        let signature = Type::Fun(Box::new(ty.clone()), Box::new(ty));
        let bytes = super::super::super::type_heap_bytes(&signature).unwrap();
        assert!(
            bytes > 1024,
            "exercise owned tuple backing, not just a Type header"
        );
        let source: SharedValues<V> = vec![value.clone(), value.clone()].into();
        for abandon in [false, true] {
            with_eval(RuntimeOptions::default(), |eval, scope| {
                let pending = pending(signature.clone(), source.clone())
                    .map_err(Control::into_error)
                    .unwrap();
                let output_bytes = scope.tracked_live_bytes();
                let acquisitions = scope.allocation_events().reservation_acquires;
                let pending = call(
                    pending
                        .step(eval.backend)
                        .map_err(Control::into_error)
                        .unwrap(),
                );
                assert_eq!(scope.tracked_live_bytes(), output_bytes + bytes);
                assert_eq!(
                    scope.allocation_events().reservation_acquires,
                    acquisitions + 1
                );
                if abandon {
                    let nested = resources::enter_profiled(RuntimeOptions::default()).unwrap();
                    drop(pending); // The lease must debit its original ledger.
                    assert_eq!(nested.tracked_live_bytes(), 0);
                    assert_eq!(scope.tracked_live_bytes(), 0);
                } else {
                    let cumulative = scope.tracked_memory().1;
                    let pending = call(
                        pending
                            .accept(eval, value.clone())
                            .map_err(Control::into_error)
                            .unwrap(),
                    );
                    assert_eq!(
                        scope.tracked_memory().1,
                        cumulative,
                        "no per-element reservation"
                    );
                    let NativeStep::Done(output) = pending
                        .accept(eval, value.clone())
                        .map_err(Control::into_error)
                        .unwrap()
                    else {
                        panic!("the second return must complete the collection")
                    };
                    assert_eq!(
                        scope.tracked_live_bytes(),
                        output_bytes,
                        "signature gone before publication"
                    );
                    drop(output);
                    assert_eq!(scope.tracked_live_bytes(), 0);
                }
            });
        }
    }

    #[test]
    fn map_signature_backing_is_lazy_and_fails_after_full_output_admission() {
        let (ty, value) = large_tuple();
        let signature = Type::Fun(Box::new(ty.clone()), Box::new(ty));
        let bytes = super::super::super::type_heap_bytes(&signature).unwrap();
        let source: SharedValues<V> = vec![value.clone(), value].into();
        let mut options = RuntimeOptions::default();
        options.resources.max_memory = 2 * size_of::<V>() + bytes - 1;
        with_eval(options, |eval, scope| {
            let pending = pending(signature.clone(), source)
                .map_err(Control::into_error)
                .unwrap();
            assert_eq!(scope.tracked_live_bytes(), 2 * size_of::<V>());
            let Err(Control::Fatal(error)) = pending.step(eval.backend) else {
                panic!("retained signature backing must exceed this budget before callback entry")
            };
            assert_eq!(error.structured().unwrap().primary, SPAN);
            assert!(error.message.contains("tracked runtime memory limit"));
            assert_eq!(
                scope.allocation_events().reservation_acquires,
                1,
                "only output slots were admitted"
            );
            assert_eq!(scope.tracked_live_bytes(), 0);
        });
        options.resources.max_memory = 1;
        with_eval(options, |eval, scope| {
            let NativeStep::Done(output) = pending(signature, Vec::<V>::new().into())
                .map_err(Control::into_error)
                .unwrap()
                .step(eval.backend)
                .map_err(Control::into_error)
                .unwrap()
            else {
                panic!("empty input must not retain or apply its signature")
            };
            assert_eq!(scope.allocation_events().reservation_acquires, 0);
            assert_eq!(scope.tracked_live_bytes(), 0);
            drop(output);
        });
    }
}
