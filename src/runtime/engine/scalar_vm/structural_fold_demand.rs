//! Resume the two curried callback stages of a checked structural reduction.
use super::super::{call_args::CallArgs, continuatio::SeededPrefix};
use super::{
    native_demand::{
        retain_native_signature, NativeFamily, NativePending, NativeRequest, NativeStep,
    },
    *,
};
use crate::{
    core::operation::TraversalShape,
    hir::executable::{NominalStructureSite, StructuralFoldSite},
    hir_eval::{resources, traversal},
};

enum Source {
    Sequence(resources::SharedValues<V>),
    Single(V),
}

impl Source {
    fn item(&self, index: usize) -> Option<&V> {
        let values: &[V] = match self {
            Self::Sequence(values) => values,
            Self::Single(value) => std::slice::from_ref(value),
        };
        values.get(index)
    }
}

enum Stage {
    Prefix { mark: usize },
    Element { mark: usize },
}

pub(super) struct FoldPending {
    reducer: V,
    signature: Type,
    source: Source,
    prefix: Option<SeededPrefix>,
    index: usize,
    stage: Stage,
    span: Span,
    _storage: resources::MemoryReservation,
}

impl FoldPending {
    fn advance(mut self: Box<Self>, eval: &Eval<'_>, accumulator: V) -> R<NativeStep> {
        let Some(item) = self.source.item(self.index) else {
            return Ok(NativeStep::Done(
                self.prefix.map_or(accumulator, SeededPrefix::publish),
            ));
        };
        let mark = eval.frames.len();
        if matches!(self.source, Source::Single(_)) {
            if let Some(request) = NativeRequest::checked_scalar_dyadic(
                &self.reducer,
                &self.signature,
                || [accumulator.clone(), item.clone()],
                self.span,
                eval.backend,
            )? {
                self.stage = Stage::Element { mark };
                return Ok(NativeStep::Call(
                    request,
                    NativePending::StructuralFold(self),
                ));
            }
        }
        let request = NativeRequest::checked(
            &self.reducer,
            &self.signature,
            accumulator,
            self.span,
            eval.backend,
        )?;
        self.stage = Stage::Prefix { mark };
        Ok(NativeStep::Call(
            request,
            NativePending::StructuralFold(self),
        ))
    }

    pub(super) fn accept(mut self: Box<Self>, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let Type::Fun(_, residual) = &self.signature else {
            return Err(invariant(self.span, "invalid checked fold reducer"));
        };
        match self.stage {
            Stage::Prefix { mark } => {
                let item = self
                    .source
                    .item(self.index)
                    .ok_or_else(|| invariant(self.span, "missing checked fold element"))?
                    .clone();
                let request =
                    NativeRequest::checked(&value, residual, item, self.span, eval.backend)?;
                self.stage = Stage::Element { mark };
                Ok(NativeStep::Call(
                    request,
                    NativePending::StructuralFold(self),
                ))
            }
            Stage::Element { mark } => {
                let Type::Fun(_, output) = residual.as_ref() else {
                    return Err(invariant(self.span, "invalid checked fold element arrow"));
                };
                eval.finish_checked_frame_scope(mark, &value, output);
                if let Some(prefix) = &mut self.prefix {
                    prefix.append(&value, self.span)?;
                }
                self.index += 1;
                self.advance(eval, value)
            }
        }
    }
}

pub(super) fn prepare(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    (args, types): (CallArgs<V>, CallArgs<Type>),
    output: &Type,
    storage: Option<resources::MemoryReservation>,
    span: Span,
) -> R<(NativeFamily, NativeStep)> {
    let invalid = || invariant(span, "invalid verified structural reduction");
    let [reducer, seed, source]: [V; 3] = args.into_vec().try_into().map_err(|_| invalid())?;
    let [signature, seed_type, source_type]: [Type; 3] =
        types.into_vec().try_into().map_err(|_| invalid())?;
    let shape = StructuralFoldSite::checked_signature(
        operation,
        &signature,
        &seed_type,
        &source_type,
        output,
    )
    .ok_or_else(invalid)?;
    eval.tick(span)?;
    let family = if operation == CoreOp::Scan {
        NativeFamily::StructuralScan
    } else {
        NativeFamily::StructuralFold
    };
    let prefix = match (operation, &source) {
        (CoreOp::Scan, V::Sequence(values)) => {
            Some(SeededPrefix::admit(values.len(), &seed, span)?)
        }
        (CoreOp::Scan, _) => return Err(invalid()),
        _ => None,
    };
    let source = match (shape, source) {
        (TraversalShape::Sequence, V::Sequence(values)) if values.is_empty() => {
            return Ok((
                family,
                NativeStep::Done(prefix.map_or(seed, SeededPrefix::publish)),
            ));
        }
        (TraversalShape::Sequence, V::Sequence(values)) => Source::Sequence(values),
        (TraversalShape::Optional | TraversalShape::Result, source) => {
            let Some(item) = traversal::selected(&source, shape, span)? else {
                return Ok((family, NativeStep::Done(seed)));
            };
            Source::Single(item.clone())
        }
        _ => return Err(invalid()),
    };
    let storage = retain_native_signature::<FoldPending>(&signature, storage, span)?;
    let step = Box::new(FoldPending {
        reducer,
        signature,
        source,
        prefix,
        index: 0,
        stage: Stage::Element {
            mark: eval.frames.len(),
        },
        span,
        _storage: storage,
    })
    .advance(eval, seed)?;
    Ok((family, step))
}

impl Machine<'_> {
    pub(super) fn structural_fold_call(
        &mut self,
        eval: &mut Eval<'_>,
        (at, dest): (Pc, Reg),
        site: StructuralFoldSite,
        args: CallArgs<V>,
        mark: usize,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified structural reduction origin");
        let node = eval.p.node(site.origin);
        let ExprKind::Call(Target::Builtin(operation), operands) = &node.kind else {
            return Err(invalid());
        };
        if *operation != site.operation {
            return Err(invalid());
        }
        let inputs = CallArgs::from_exact(
            operands
                .iter()
                .map(|id| eval.type_at(&eval.p.node(*id).ty, self.active.env)),
        );
        let output = eval.type_at(&node.ty, self.active.env);
        if matches!(site.shape, TraversalShape::Abstract(_))
            && inputs
                .last()
                .is_some_and(|source| source.nominal_parts().is_some())
        {
            let (role, method, _) =
                NominalStructureSite::live_selection(eval.p, CoreOp::Fold, &inputs, &output)
                    .ok_or_else(invalid)?;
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
            .demand_return_site(self.active.function, at, Callee::StructuralFold(site))
            .filter(|owner| owner.resume == self.active.pc && owner.dest == dest)
            .ok_or_else(invalid)?;
        self.scopes.last_mut().ok_or_else(invalid)?.builtin = true;
        let (family, step) = prepare(eval, *operation, (args, inputs), &output, None, span)?;
        self.advance_native(eval, destination, family, step, None, span)
    }
}
