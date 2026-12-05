//! The checked two-stage callback protocol for suspended native reductions.
use super::{native_demand::NativeRequest, *};

pub(super) enum DyadicStage {
    Prefix { item: V, mark: usize },
    Item { mark: Option<usize> },
}

pub(super) enum DyadicReturn {
    Request(NativeRequest),
    Value(V),
}

impl DyadicStage {
    pub(super) fn request(
        eval: &Eval<'_>,
        callback: &V,
        signature: &Type,
        [first, item]: [V; 2],
        span: Span,
    ) -> R<(NativeRequest, Self)> {
        if let Some(request) = NativeRequest::checked_scalar_dyadic(
            callback,
            signature,
            || [first.clone(), item.clone()],
            span,
            eval.backend,
        )? {
            Ok((request, Self::Item { mark: None }))
        } else {
            let request = NativeRequest::checked(callback, signature, first, span, eval.backend)?;
            Ok((
                request,
                Self::Prefix {
                    item,
                    mark: eval.frames.len(),
                },
            ))
        }
    }

    pub(super) fn accept(
        &mut self,
        eval: &mut Eval<'_>,
        signature: &Type,
        value: V,
        span: Span,
    ) -> R<DyadicReturn> {
        let Type::Fun(_, residual) = signature else {
            return Err(invariant(
                span,
                "native callback lost its checked signature",
            ));
        };
        match std::mem::replace(self, Self::Item { mark: None }) {
            Self::Prefix { item, mark } => {
                let request = NativeRequest::checked(&value, residual, item, span, eval.backend)?;
                *self = Self::Item { mark: Some(mark) };
                Ok(DyadicReturn::Request(request))
            }
            Self::Item { mark } => {
                if let Some(mark) = mark {
                    let Type::Fun(_, output) = residual.as_ref() else {
                        return Err(invariant(
                            span,
                            "native callback lost its checked result type",
                        ));
                    };
                    eval.finish_checked_frame_scope(mark, &value, output);
                }
                Ok(DyadicReturn::Value(value))
            }
        }
    }
}
