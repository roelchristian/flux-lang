//! Pure Option, Result and sequence contexts. These operations are dispatched
//! by the checked CoreOp, never by searching runtime operand tags for a match.
use crate::core::operation::{ContextForm, ContextKind, TraversalShape};
use crate::hir_eval::{
    array::Dense, error, invariant, resources, succeeded, traversal, Control, CoreOp, Eval, Rc,
    Span, Type, R, V,
};

#[derive(Clone, Copy)]
pub(in crate::hir_eval) enum Partial {
    Option,
    Result,
}

impl Partial {
    pub(in crate::hir_eval) fn open(self, value: &V, span: Span) -> R<Result<&V, V>> {
        match (self, value) {
            (Self::Option, V::Optional(Some(value))) | (Self::Result, V::Outcome(Ok(value))) => {
                Ok(Ok(value))
            }
            (Self::Option, V::Optional(None)) => Ok(Err(V::Optional(None))),
            (Self::Result, V::Outcome(Err(failure))) => {
                Ok(Err(V::Outcome(Err(Rc::clone(failure)))))
            }
            _ => Err(invalid(span)),
        }
    }

    pub(in crate::hir_eval) fn close(self, value: V) -> V {
        match self {
            Self::Option => V::Optional(Some(Rc::new(value))),
            Self::Result => succeeded(value),
        }
    }
}

fn invalid(span: Span) -> Control {
    invariant(span, "invalid checked context combinator operands")
}

fn sequence_limit(span: Span) -> Control {
    error(
        span,
        "context combinator output exceeds the collection limit",
    )
}

fn seq(value: &V, span: Span) -> R<&[V]> {
    match value {
        V::Sequence(items) => Ok(items),
        _ => Err(invalid(span)),
    }
}

/// The pre-Fundamenta vector holds its capacity leases while being built.
/// When stacked on Fundamenta, finish adopts them into the sequence backing.
#[derive(Default)]
pub(in crate::hir_eval) struct OutputBuffer {
    items: Vec<V>,
    leases: Vec<resources::MemoryReservation>,
}

impl OutputBuffer {
    pub(in crate::hir_eval) fn reserve(&mut self, count: usize, exact: bool, span: Span) -> R<()> {
        let limit = resources::limits().max_elements;
        let required = self
            .items
            .len()
            .checked_add(count)
            .filter(|&len| len <= limit)
            .ok_or_else(|| sequence_limit(span))?;
        let capacity = self.items.capacity();
        if required <= capacity {
            return Ok(());
        }

        // Growing a successful prefix should not fail just because there
        // isn't room for the amortized extra capacity, or reserve the unused
        // suffix of a traversal which is about to return a typed failure.
        let target = if exact {
            required
        } else {
            let available = resources::available_memory() / std::mem::size_of::<V>().max(1);
            capacity
                .saturating_mul(2)
                .min(limit)
                .min(capacity.saturating_add(available))
                .max(required)
        };
        let lease =
            resources::reserve_for::<V>(target - capacity).map_err(|why| error(span, why))?;
        self.items
            .try_reserve_exact(target - self.items.len())
            .map_err(|_| error(span, "context combinator allocation failed"))?;
        self.leases.push(lease);
        Ok(())
    }

    pub(in crate::hir_eval) fn application(functions: usize, inputs: usize, span: Span) -> R<Self> {
        let count = functions
            .checked_mul(inputs)
            .ok_or_else(|| sequence_limit(span))?;
        let mut buffer = Self::default();
        buffer.reserve(count, true, span)?;
        Ok(buffer)
    }

    pub(in crate::hir_eval) fn items(&self) -> &[V] {
        &self.items
    }

    pub(in crate::hir_eval) fn push(&mut self, value: V) {
        self.items.push(value);
    }

    pub(in crate::hir_eval) fn append(
        &mut self,
        items: &[V],
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<()> {
        self.reserve(items.len(), false, span)?;
        eval.charge_work(items.len(), span)?;
        self.items.extend_from_slice(items);
        Ok(())
    }

    fn accept_partial(&mut self, context: Partial, value: V, span: Span) -> R<Result<(), V>> {
        match context.open(&value, span)? {
            Ok(item) => {
                self.reserve(1, false, span)?;
                self.items.push(item.clone());
                Ok(Ok(()))
            }
            Err(stopped) => Ok(Err(stopped)),
        }
    }

    pub(in crate::hir_eval) fn finish(self) -> V {
        V::Sequence(self.finish_cells())
    }
    fn finish_cells(self) -> resources::SharedValues<V> {
        resources::SharedValues::adopt(self.items, self.leases)
    }
}

fn invoke(eval: &mut Eval<'_>, f: &V, value: &V, input: &Type, output: &Type, span: Span) -> R<V> {
    invoke_owned(eval, f, value.clone(), input, output, span)
}

#[inline(always)]
fn invoke_owned(
    eval: &mut Eval<'_>,
    f: &V,
    value: V,
    input: &Type,
    output: &Type,
    span: Span,
) -> R<V> {
    eval.stream_frame_scope(output, |eval| {
        eval.apply_unary(f.clone(), value, input.clone(), output.clone(), span)
    })
}

fn apply_partial(
    context: Partial,
    contexts: (&V, &V),
    types: (&Type, &Type),
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    // Even when both fail, the function context supplies the failure.
    let f = match context.open(contexts.0, span)? {
        Ok(f) => f,
        Err(failed) => return Ok(failed),
    };
    let value = match context.open(contexts.1, span)? {
        Ok(value) => value,
        Err(failed) => return Ok(failed),
    };
    Ok(context.close(invoke(eval, f, value, types.0, types.1, span)?))
}

fn lift_partial(
    context: Partial,
    callback: &V,
    (left, right): (&V, &V),
    (first, remaining): (&Type, &Type),
    (second, output): (&Type, &Type),
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let x = match context.open(left, span)? {
        Ok(x) => x,
        Err(failed) => return Ok(failed),
    };
    // The first curried stage is the map. In a strict language it can fail
    // before the right context is examined, even if that context is empty.
    let f = invoke(eval, callback, x, first, remaining, span)?;
    let y = match context.open(right, span)? {
        Ok(y) => y,
        Err(failed) => return Ok(failed),
    };
    Ok(context.close(invoke(eval, &f, y, second, output, span)?))
}

fn sequence_apply(
    functions: &[V],
    xs: &[V],
    input: &Type,
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let mut result = OutputBuffer::application(functions.len(), xs.len(), span)?;
    if !xs.is_empty() {
        for f in functions {
            for x in xs {
                eval.tick(span)?;
                result.items.push(invoke(eval, f, x, input, output, span)?);
            }
        }
    }
    Ok(result.finish())
}

pub(in crate::hir_eval) trait PartialTraversalSource {
    fn items(&self) -> traversal::Many<'_>;
}

impl PartialTraversalSource for resources::SharedValues<V> {
    fn items(&self) -> traversal::Many<'_> {
        traversal::Many::Sequence(self)
    }
}

impl PartialTraversalSource for Rc<Dense> {
    fn items(&self) -> traversal::Many<'_> {
        traversal::Many::Dense(self)
    }
}

/// The owning driver receives one leaf only after its original poll and
/// work charge. Pending is a one-shot token: accept can finish or request the
/// next leaf, and a typed stop never reads or admits space for the suffix.
pub(in crate::hir_eval) struct PartialTraversal<T> {
    context: Partial,
    source: T,
    index: usize,
    output: OutputBuffer,
    span: Span,
}

pub(in crate::hir_eval) type PartialSequence = PartialTraversal<resources::SharedValues<V>>;

#[allow(clippy::large_enum_variant)]
pub(in crate::hir_eval) enum PartialStep<T = resources::SharedValues<V>> {
    Done(V),
    Call(V, PartialPending<T>),
}

pub(in crate::hir_eval) struct PartialPending<T = resources::SharedValues<V>>(PartialTraversal<T>);

impl<T: PartialTraversalSource> PartialTraversal<T> {
    pub(in crate::hir_eval) fn open(op: CoreOp, source: T, span: Span) -> R<Self> {
        let context = match op {
            CoreOp::OptTraverse | CoreOp::OptCollect => Partial::Option,
            CoreOp::ResTraverse | CoreOp::ResCollect => Partial::Result,
            _ => return Err(invalid(span)),
        };
        Ok(Self {
            context,
            source,
            index: 0,
            output: OutputBuffer::default(),
            span,
        })
    }

    pub(in crate::hir_eval) fn step(self, eval: &mut Eval<'_>) -> R<PartialStep<T>> {
        let items = self.source.items();
        if self.index == items.len() {
            let value = items.rebuild(self.output.finish_cells(), self.span)?;
            return Ok(PartialStep::Done(self.context.close(value)));
        }
        eval.tick(self.span)?;
        let argument = items.get(self.index).ok_or_else(|| invalid(self.span))?;
        Ok(PartialStep::Call(argument, PartialPending(self)))
    }
}

impl<T: PartialTraversalSource> PartialPending<T> {
    pub(in crate::hir_eval) fn accept(self, eval: &mut Eval<'_>, value: V) -> R<PartialStep<T>> {
        let mut cursor = self.0;
        if let Err(stopped) = cursor
            .output
            .accept_partial(cursor.context, value, cursor.span)?
        {
            return Ok(PartialStep::Done(stopped));
        }
        cursor.index += 1;
        cursor.step(eval)
    }
}

fn traverse(
    op: CoreOp,
    source: impl PartialTraversalSource,
    mut project: impl FnMut(&mut Eval<'_>, V) -> R<V>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let mut step = PartialTraversal::open(op, source, span)?.step(eval)?;
    loop {
        match step {
            PartialStep::Done(result) => return Ok(result),
            PartialStep::Call(argument, pending) => {
                let value = project(eval, argument)?;
                step = pending.accept(eval, value)?;
            }
        }
    }
}

struct Dimension {
    choices: resources::SharedValues<V>,
    at: usize,
}

/// Gather choices before expanding. An empty choice stops traversal before
/// any callback to its right, even when the earlier product would overflow.
pub(in crate::hir_eval) struct SequenceChoices(resources::TrackedVec<Dimension>);

impl SequenceChoices {
    pub(in crate::hir_eval) fn new() -> Self {
        Self(resources::TrackedVec::new())
    }

    pub(in crate::hir_eval) fn accept(&mut self, value: V, span: Span) -> R<Option<V>> {
        let V::Sequence(choices) = value else {
            return Err(invalid(span));
        };
        if choices.is_empty() {
            return resources::SharedValues::try_collect(0, span, [])
                .map(|items| Some(V::Sequence(items)));
        }
        choices.track().map_err(|why| error(span, why))?;
        self.0
            .try_push(Dimension { choices, at: 0 })
            .map_err(|why| error(span, why))?;
        Ok(None)
    }

    pub(in crate::hir_eval) fn finish(self, eval: &mut Eval<'_>, span: Span) -> R<V> {
        let mut dimensions = self.0;
        let limit = resources::limits().max_elements;
        let width = dimensions.len();
        if width > limit {
            return Err(sequence_limit(span));
        }
        let count = dimensions.iter().try_fold(1usize, |count, dim| {
            count
                .checked_mul(dim.choices.len())
                .filter(|&count| count <= limit)
                .ok_or_else(|| sequence_limit(span))
        })?;
        // Admit both the outer slots and all the row slots before allocating
        // either. Each row takes its own lease, which survives if only the row
        // escapes; reservation transfer does not charge it twice.
        let slots = width
            .checked_add(1)
            .and_then(|width| width.checked_mul(count))
            .ok_or_else(|| sequence_limit(span))?;
        eval.charge_work(slots, span)?;
        let mut memory = resources::reserve_for::<V>(slots).map_err(|why| error(span, why))?;
        let outer = memory
            .split_for::<V>(count)
            .map_err(|why| error(span, why))?;
        let rows = (0..count).map(|row| {
            if row % 256 == 0 {
                eval.charge_work(0, span)?;
            }
            let lease = memory
                .split_for::<V>(width)
                .map_err(|why| error(span, why))?;
            let items = dimensions.iter().enumerate().map(|(index, dim)| {
                if index != 0 && index % 256 == 0 {
                    eval.charge_work(0, span)?;
                }
                Ok(dim.choices[dim.at].clone())
            });
            let values =
                resources::SharedValues::try_build_with_slots(width, items, lease, |why| {
                    error(span, why)
                })?;
            for dim in dimensions.iter_mut().rev() {
                dim.at += 1;
                if dim.at < dim.choices.len() {
                    break;
                }
                dim.at = 0;
            }
            Ok(V::Sequence(values))
        });
        let product = resources::SharedValues::try_build_with_slots(count, rows, outer, |why| {
            error(span, why)
        })?;
        Ok(V::Sequence(product))
    }
}

fn sequence_product(
    source: &[V],
    mut project: impl FnMut(&mut Eval<'_>, &V) -> R<V>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let mut choices = SequenceChoices::new();
    for value in source {
        eval.tick(span)?;
        if let Some(empty) = choices.accept(project(eval, value)?, span)? {
            return Ok(empty);
        }
    }
    choices.finish(eval, span)
}

fn optional_utility(
    op: CoreOp,
    values: &[V],
    types: &[Type],
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use crate::types::Prim;
    use CoreOp::*;
    let optional = Partial::Option;
    let unit = Type::Prim(Prim::Unit);
    match (op, values, types) {
        (OptOrElse, [deferred, source], [_, Type::Optional(_)]) => {
            match optional.open(source, span)? {
                Ok(_) => Ok(source.clone()),
                Err(_) => invoke(eval, deferred, &V::Unit, &unit, output, span),
            }
        }
        (OptFilter, [predicate, source], [_, Type::Optional(item)]) => {
            let value = match optional.open(source, span)? {
                Ok(value) => value,
                Err(absent) => return Ok(absent),
            };
            match invoke(eval, predicate, value, item, &Type::Prim(Prim::B), span)? {
                V::Bool(true) => Ok(source.clone()),
                V::Bool(false) => Ok(V::Optional(None)),
                _ => Err(invalid(span)),
            }
        }
        (OptFold, [absent, present, source], [_, _, Type::Optional(item)]) => {
            match optional.open(source, span)? {
                Ok(value) => invoke(eval, present, value, item, output, span),
                Err(_) => invoke(eval, absent, &V::Unit, &unit, output, span),
            }
        }
        (OptJoin, [source], [_]) => match optional.open(source, span)? {
            Ok(inner @ V::Optional(_)) => Ok(inner.clone()),
            Ok(_) => Err(invalid(span)),
            Err(absent) => Ok(absent),
        },
        (OptZip, [left, right], [_, _]) => {
            let Ok(left) = optional.open(left, span)? else {
                return Ok(V::Optional(None));
            };
            let Ok(right) = optional.open(right, span)? else {
                return Ok(V::Optional(None));
            };
            let fields = resources::SharedValues::try_collect(
                2,
                span,
                [Ok(left.clone()), Ok(right.clone())],
            )?;
            Ok(optional.close(V::Tuple(fields)))
        }
        (OptGuard, [V::Bool(true)], [_]) => Ok(optional.close(V::Unit)),
        (OptGuard, [V::Bool(false)], [_]) => Ok(V::Optional(None)),
        _ => Err(invalid(span)),
    }
}

/// Seq kernels keep their established allocation/ordering semantics.
pub(super) fn nonsequence_shape(op: CoreOp, types: &[Type]) -> Option<TraversalShape> {
    op.context_signature()?
        .traversal_shape(types.last()?)
        .filter(|&shape| shape != TraversalShape::Sequence)
}

/// A zero-or-one traversal keeps the source shape separate from the effect.
pub(in crate::hir_eval) struct SingleTraversal {
    kind: ContextKind,
    shape: TraversalShape,
    span: Span,
}

impl SingleTraversal {
    pub(in crate::hir_eval) fn open(
        op: CoreOp,
        shape: TraversalShape,
        source: &V,
        span: Span,
    ) -> R<Result<(Self, &V), V>> {
        let kind = op.context_signature().ok_or_else(|| invalid(span))?.kind;
        if let Some(value) = traversal::selected(source, shape, span)? {
            return Ok(Ok((Self { kind, shape, span }, value)));
        }
        // An empty structure is a successful value of the effect.
        let value = match kind {
            ContextKind::Optional => Partial::Option.close(source.clone()),
            ContextKind::Result => succeeded(source.clone()),
            ContextKind::Sequence => V::Sequence(resources::SharedValues::try_collect(
                1,
                span,
                [Ok(source.clone())],
            )?),
            _ => return Err(invalid(span)),
        };
        Ok(Err(value))
    }

    pub(in crate::hir_eval) fn accept(self, projected: V, eval: &mut Eval<'_>) -> R<V> {
        let Self { kind, shape, span } = self;
        match kind {
            ContextKind::Optional | ContextKind::Result => {
                let context = if kind == ContextKind::Optional {
                    Partial::Option
                } else {
                    Partial::Result
                };
                match context.open(&projected, span)? {
                    Ok(value) => Ok(context.close(traversal::replace(shape, value.clone(), span)?)),
                    Err(failed) => Ok(failed),
                }
            }
            ContextKind::Sequence => {
                let xs = seq(&projected, span)?;
                let mut output = OutputBuffer::default();
                output.reserve(xs.len(), true, span)?;
                eval.charge_work(xs.len(), span)?;
                for (i, item) in xs.iter().enumerate() {
                    if i % 256 == 0 {
                        eval.charge_work(0, span)?;
                    }
                    output
                        .items
                        .push(traversal::replace(shape, item.clone(), span)?);
                }
                Ok(output.finish())
            }
            _ => Err(invalid(span)),
        }
    }
}

fn traverse_single(
    op: CoreOp,
    shape: TraversalShape,
    values: &[V],
    types: &[Type],
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let source = values.last().ok_or_else(|| invalid(span))?;
    let (pending, value) = match SingleTraversal::open(op, shape, source, span)? {
        Ok(selected) => selected,
        Err(empty) => return Ok(empty),
    };
    eval.tick(span)?;
    let projected = match (values, types) {
        ([_], [_]) => value.clone(),
        ([f, _], [Type::Fun(input, mapped), _]) => invoke(eval, f, value, input, mapped, span)?,
        _ => return Err(invalid(span)),
    };
    pending.accept(projected, eval)
}

fn traverse_dense(
    op: CoreOp,
    values: &[V],
    types: &[Type],
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let Some(V::Dense(dense)) = values.last() else {
        return Err(invalid(span));
    };
    traverse(
        op,
        Rc::clone(dense),
        |eval, element| match (values, types) {
            ([_], [_]) => Ok(element),
            ([f, _], [Type::Fun(input, mapped), _]) => {
                invoke(eval, f, &element, input, mapped, span)
            }
            _ => Err(invalid(span)),
        },
        eval,
        span,
    )
}

/// Preserve the direct contextual callback's checked instance and frame
/// accounting, including fallback to a specialized function-reference type.
fn map_or_bind_partial(
    kind: ContextKind,
    form: ContextForm,
    (callback, source): (&V, &V),
    types: &[Type],
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    let context = match kind {
        ContextKind::Optional => Partial::Option,
        ContextKind::Result => Partial::Result,
        _ => return Err(invalid(span)),
    };
    let value = match context.open(source, span)? {
        Ok(value) => value,
        Err(stopped) => return Ok(stopped),
    };
    let (callback_input, callback_output) = match types.first() {
        Some(Type::Fun(input, output)) => (Some(input.as_ref()), Some(output.as_ref())),
        _ => (None, None),
    };
    let input = types
        .get(1)
        .and_then(|ty| kind.parts(ty))
        .map(|(item, _)| item);
    let result = kind.parts(output).map(|(item, _)| {
        if form == ContextForm::Bind {
            output
        } else {
            item
        }
    });
    let concrete = |ty: &&Type| !matches!(ty, Type::Var(_));
    let checked_input = input.filter(concrete).or(callback_input).or(input);
    let checked_output = result.filter(concrete).or(callback_output).or(result);
    let mapped = eval.apply_checked(
        callback.clone(),
        vec![value.clone()],
        checked_input.map(|ty| vec![ty.clone()]),
        checked_output.cloned(),
        span,
    )?;
    if form == ContextForm::Map {
        Ok(context.close(mapped))
    } else if matches!(
        (context, &mapped),
        (Partial::Option, V::Optional(_)) | (Partial::Result, V::Outcome(_))
    ) {
        Ok(mapped)
    } else {
        Err(invalid(span))
    }
}

pub(super) fn apply(
    op: CoreOp,
    values: &[V],
    types: &[Type],
    output: &Type,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    if let Some(shape) = nonsequence_shape(op, types) {
        return if shape == TraversalShape::Dense {
            traverse_dense(op, values, types, eval, span)
        } else {
            traverse_single(op, shape, values, types, eval, span)
        };
    }
    if op.optional_utility() {
        return optional_utility(op, values, types, output, eval, span);
    }
    if let Some(signature) = op.context_signature() {
        match (signature.kind, signature.form, values) {
            (ContextKind::Optional, ContextForm::Pure, [value]) => {
                return Ok(Partial::Option.close(value.clone()));
            }
            (ContextKind::Result, ContextForm::Pure, [value]) => {
                return Ok(Partial::Result.close(value.clone()));
            }
            (ContextKind::Sequence, ContextForm::Pure, [value]) => {
                if resources::limits().max_elements == 0 {
                    return Err(error(span, "sequence exceeds the collection limit"));
                }
                return Ok(V::Sequence(resources::SharedValues::try_collect(
                    1,
                    span,
                    [Ok(value.clone())],
                )?));
            }
            (
                kind @ (ContextKind::Optional | ContextKind::Result),
                form @ (ContextForm::Map | ContextForm::Bind),
                [callback, source],
            ) => {
                return map_or_bind_partial(
                    kind,
                    form,
                    (callback, source),
                    types,
                    output,
                    eval,
                    span,
                );
            }
            _ => {}
        }
    }
    match (op, values, types, output) {
        (OptAp, [f, x], [_, Type::Optional(input)], Type::Optional(output)) => {
            apply_partial(Partial::Option, (f, x), (input, output), eval, span)
        }
        (ResAp, [f, x], [_, Type::Result(input, _)], Type::Result(output, _)) => {
            apply_partial(Partial::Result, (f, x), (input, output), eval, span)
        }
        (OptCollect, [V::Sequence(xs)], [Type::Seq(_)], Type::Optional(_)) => {
            traverse(op, xs.clone(), |_, x| Ok(x), eval, span)
        }
        (
            OptTraverse | ResTraverse,
            [f, V::Sequence(xs)],
            [Type::Fun(_, mapped), Type::Seq(input)],
            _,
        ) => traverse(
            op,
            xs.clone(),
            |eval, x| invoke_owned(eval, f, x, input, mapped, span),
            eval,
            span,
        ),
        (
            ResBimap,
            [f, g, V::Outcome(value)],
            [_, _, Type::Result(input_ok, input_err)],
            Type::Result(output_ok, output_err),
        ) => match value {
            Ok(value) => Ok(succeeded(invoke(
                eval, f, value, input_ok, output_ok, span,
            )?)),
            Err(failure) => {
                let mapped = invoke(eval, g, &failure.payload, input_err, output_err, span)?;
                let mut failure = Rc::clone(failure);
                Rc::make_mut(&mut failure).payload = Rc::new(mapped);
                Ok(V::Outcome(Err(failure)))
            }
        },
        (SeqAp, [functions, xs], [Type::Seq(_), Type::Seq(input)], Type::Seq(output)) => {
            sequence_apply(
                seq(functions, span)?,
                seq(xs, span)?,
                input,
                output,
                eval,
                span,
            )
        }
        (
            SeqLift2,
            [f, left, right],
            [Type::Fun(first, remaining), Type::Seq(_), Type::Seq(second)],
            Type::Seq(output),
        ) => {
            let left = seq(left, span)?;
            let mut functions = OutputBuffer::default();
            functions.reserve(left.len(), true, span)?;
            // All left stages precede every right-stage callback invocation.
            // Do not fuse this into a single loop: callback failure order matters.
            for item in left {
                eval.tick(span)?;
                functions
                    .items
                    .push(invoke(eval, f, item, first, remaining, span)?);
            }
            sequence_apply(
                &functions.items,
                seq(right, span)?,
                second,
                output,
                eval,
                span,
            )
        }
        (
            OptLift2,
            [f, left, right],
            [Type::Fun(first, remaining), Type::Optional(_), Type::Optional(second)],
            Type::Optional(output),
        ) => lift_partial(
            Partial::Option,
            f,
            (left, right),
            (first, remaining),
            (second, output),
            eval,
            span,
        ),
        (
            ResLift2,
            [f, left, right],
            [Type::Fun(first, remaining), Type::Result(..), Type::Result(second, _)],
            Type::Result(output, _),
        ) => lift_partial(
            Partial::Result,
            f,
            (left, right),
            (first, remaining),
            (second, output),
            eval,
            span,
        ),
        (ResJoin, [source], _, Type::Result(..)) => match Partial::Result.open(source, span)? {
            Ok(inner @ V::Outcome(_)) => Ok(inner.clone()),
            Err(failed) => Ok(failed),
            _ => Err(invalid(span)),
        },
        (SeqJoin, [source], _, Type::Seq(_)) => {
            let mut result = OutputBuffer::default();
            for inner in seq(source, span)? {
                eval.tick(span)?;
                result.append(seq(inner, span)?, eval, span)?;
            }
            Ok(result.finish())
        }
        (SeqCollect, [xs], [Type::Seq(_)], Type::Seq(_)) => {
            sequence_product(seq(xs, span)?, |_, x| Ok(x.clone()), eval, span)
        }
        (SeqTraverse, [f, xs], [Type::Fun(_, mapped), Type::Seq(input)], Type::Seq(_)) => {
            sequence_product(
                seq(xs, span)?,
                |eval, x| invoke(eval, f, x, input, mapped, span),
                eval,
                span,
            )
        }
        (SeqBind, [f, xs], [_, Type::Seq(input)], Type::Seq(_)) => {
            let mut result = OutputBuffer::default();
            for x in seq(xs, span)? {
                eval.tick(span)?;
                let items = invoke(eval, f, x, input, output, span)?;
                result.append(seq(&items, span)?, eval, span)?;
            }
            Ok(result.finish())
        }
        _ => Err(invalid(span)),
    }
}
