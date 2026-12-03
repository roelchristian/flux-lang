//! Common post-operand invocation of a source-bound native call.
use super::{evidence::dynamic_schema_operation, primitives::witnessed_op, scalar_vm, Eval};
use crate::{
    hir::{CoreOp, ExprId, KernelCallDescriptor},
    hir_eval::{invariant, R, V},
};

impl Eval<'_> {
    /// The caller owns expression entry and operand evaluation. The native
    /// operation owns its existing charges, shape guards, callbacks and host
    /// effect protocol. There is no retry or re-evaluation here.
    ///
    /// Keep the invocation in the existing owned-vector native bridge;
    /// introducing another frame would narrow physical callback headroom.
    #[inline(always)]
    pub(super) fn invoke_kernel_call(
        &mut self,
        origin: ExprId,
        call: &KernelCallDescriptor<'_>,
        env: usize,
        values: Vec<V>,
    ) -> R<V> {
        let operation = call.operation();
        let ty = self.type_for_dispatch(call.result(), env);
        let span = call.span();
        if let (CoreOp::Fold, Some(images)) = (operation, self.executable) {
            // Continuatio owns the stage/return protocol. Check the same
            // authored fold and callback before starting its continuation.
            let eligible = images
                .fold_site(origin)
                .is_some_and(|site| site.operands == call.operands());
            if eligible
                && values
                    .first()
                    .is_some_and(|f| scalar_vm::can_resume_fold(self.p, f, images))
            {
                self.tick(span)?;
                let Ok([f, seed, source]) = <[V; 3]>::try_from(values) else {
                    return Err(invariant(span, "verified fold requires three operands"));
                };
                return scalar_vm::run_fold(self, images, f, seed, source, span);
            }
        }

        if let Some(op) = witnessed_op(operation) {
            let inputs = call
                .operands()
                .iter()
                .map(|id| self.type_at(&self.p.node(*id).ty, env))
                .collect::<Vec<_>>();
            self.witnessed_core(op, values, &inputs, &ty, call.schema(), span)
        } else {
            let layout = if dynamic_schema_operation(operation) && self.type_scope(env).is_some() {
                self.p.instance_schema(&ty)
            } else {
                None
            };
            self.core(
                operation,
                values,
                &ty,
                layout.as_ref().or(call.schema()),
                call.lift(),
                span,
            )
        }
    }
}

impl Eval<'_> {
    /// Confirm the packed implementation produced a value, rather than
    /// inferring the selected path from the matrix's type or final layout.
    pub(in crate::hir_eval) fn record_packed_matrix_product(&self) {
        self.record(super::measure::Event::PackedMatrixProduct);
    }
}
