//! Strict scalar lift over the shared sequence and dense broadcast geometry.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::ScalarLiftSite,
    hir_eval::{
        array::aligned::{self, AlignedRows},
        resources,
    },
};

pub(super) struct ScalarLiftPending {
    rows: AlignedRows,
    callable: V,
    target: FunctionId,
    item: Type,
    width: usize,
    span: Span,
    _cells: Option<resources::MemoryReservation>,
    _storage: resources::MemoryReservation,
}

impl ScalarLiftPending {
    fn request(self: Box<Self>) -> R<NativeStep> {
        let args = CallArgs::try_from_exact(
            (0..self.width).map(|column| self.rows.argument(column, self.span)),
        )?;
        let request = NativeRequest::scalar_lift(
            (self.callable.clone(), self.target),
            args,
            self.item.clone(),
            self.span,
        )?;
        Ok(NativeStep::Call(request, NativePending::ScalarLift(self)))
    }

    pub(super) fn accept(mut self: Box<Self>, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        self.rows.push(value, self.span)?;
        if self.rows.next(eval, self.span)? {
            self.request()
        } else {
            self.rows.finish(self.span).map(NativeStep::Done)
        }
    }
}

impl Machine<'_> {
    pub(super) fn scalar_lift_operation(
        &mut self,
        eval: &mut Eval<'_>,
        (at, dest): (Pc, Reg),
        site: ScalarLiftSite,
        (callable, args): (Option<V>, CallArgs<V>),
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified scalar lift");
        let node = eval.p.node(site.origin);
        let ExprKind::Call(target, operands) = &node.kind else {
            return Err(invalid());
        };
        let width = usize::from(site.width);
        if node.span != span || operands.len() != width || args.len() != width {
            return Err(invalid());
        }
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::ScalarLift(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;
        let env = self.active.env;
        let output = eval.type_at(&node.ty, env);
        let types: Vec<_> = operands
            .iter()
            .map(|id| eval.type_at(&eval.p.node(*id).ty, env))
            .collect();
        let args = args.into_vec();
        if let (Target::Builtin(operation), None, None) = (target, site.target, callable.as_ref()) {
            let value = aligned::scalar(
                (&args, &types),
                &output,
                eval,
                span,
                true,
                |eval, cells, item| eval.core(*operation, cells.into_vec(), item, None, None, span),
            )?;
            return self.put(dest, value, span);
        }
        let (Target::Symbol(_), Some(target), Some(callable)) = (target, site.target, callable)
        else {
            return Err(invalid());
        };
        let signature = node.callee_type.as_ref().ok_or_else(invalid)?;
        let callable = eval.specialize_fun(callable, signature, env);
        eval.tick(span)?;
        let cells = (width > 2)
            .then(|| resources::reserve_for::<V>(width))
            .transpose()
            .map_err(|why| error(span, why))?;
        let mut rows = AlignedRows::scalar(args, &types, matches!(output, Type::Seq(_)), span)?;
        if !rows.next(eval, span)? {
            return self.put(dest, rows.finish(span)?, span);
        }
        let signature = eval.type_at(signature, env);
        let (actual, bound) = super::captura::checked_user_callable(
            self.image,
            eval.p,
            eval.callable_descriptors.as_deref(),
            &callable,
            &signature,
            span,
        )?;
        if actual != target || bound != 0 {
            return Err(invalid());
        }
        self.preflight_inherited_callable(eval, target, &callable, span)?;
        let item = match output {
            Type::Seq(item) => *item,
            output => output.array_element().ok_or_else(invalid)?.clone(),
        };
        if !matches!(item, Type::Prim(_)) {
            return Err(invalid());
        }
        let storage =
            resources::reserve_for::<ScalarLiftPending>(1).map_err(|why| error(span, why))?;
        let step = Box::new(ScalarLiftPending {
            rows,
            callable,
            target,
            item,
            width,
            span,
            _cells: cells,
            _storage: storage,
        })
        .request()?;
        self.advance_native(
            eval,
            destination,
            NativeFamily::MultiInput,
            step,
            None,
            span,
        )
    }
}
