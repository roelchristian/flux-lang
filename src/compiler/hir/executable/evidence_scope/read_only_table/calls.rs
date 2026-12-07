//! Checked saturated calls and bounded concrete prefixes of named readers.
use super::*;

pub(in crate::compiler::hir::executable::evidence_scope) struct ReaderCall {
    pub(in crate::compiler::hir::executable::evidence_scope) arguments: Vec<ExprId>,
    pub(in crate::compiler::hir::executable::evidence_scope) callees: Vec<ExprId>,
}

struct RetainedReader {
    body: ExprId,
    bound: usize,
    callees: Vec<ExprId>,
}

impl ReadOnlyTables {
    pub(in crate::compiler::hir::executable::evidence_scope) fn call(
        &self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        origin: ExprId,
        verified: impl Fn(ExprId) -> bool,
    ) -> Option<ReaderCall> {
        let node = source.node(origin);
        if node.table_schema != source.instance_schema(&node.ty) || node.lift_mode.is_some() {
            return None;
        }
        match &node.kind {
            ExprKind::Call(Target::Symbol(symbol), args) => {
                let body = bindings.callable_body(*symbol)?;
                let descriptor = source.callable_descriptor(body)?;
                let slots = self.direct_bodies.get(&body)?;
                if descriptor.formals.len() != args.len() {
                    return None;
                }
                let mut arguments = Vec::new();
                let mut position = 0;
                let fits = table_operand::checked_arguments_with(
                    source,
                    origin,
                    &descriptor.declared,
                    args,
                    |_, operand| {
                        let ty = &source.node(operand).ty;
                        let closed = closed_type(ty);
                        let accepted = closed
                            || slots.binary_search(&position).is_ok()
                                && fixed_symbolic_table(ty)
                                && verified(operand);
                        if accepted && !closed {
                            arguments.push(operand);
                        }
                        position += 1;
                        accepted
                    },
                );
                (fits && !arguments.is_empty()).then_some(ReaderCall {
                    arguments,
                    callees: Vec::new(),
                })
            }
            ExprKind::Call(Target::Builtin(CoreOp::Apply), args) => {
                let &[callee, operand] = args.as_slice() else {
                    return None;
                };
                if node.callee_type.is_some()
                    || !fixed_symbolic_table(&source.node(operand).ty)
                    || !verified(operand)
                {
                    return None;
                }
                let signature @ Type::Fun(input, output) = &source.node(callee).ty else {
                    return None;
                };
                let reader = named_reader(source, bindings, callee)?;
                let descriptor = source.callable_descriptor(reader.body)?;
                let slots = self.direct_bodies.get(&reader.body)?;
                let residual = after_prefix(&descriptor.declared, reader.bound)?;
                (descriptor.formals.len() == reader.bound + 1
                    && slots.binary_search(&reader.bound).is_ok()
                    && equivalent_type(input, &source.node(operand).ty)
                    && equivalent_type(output, &node.ty)
                    && signature_instance_in(Some(source), residual, signature))
                .then_some(ReaderCall {
                    arguments: vec![operand],
                    callees: reader.callees,
                })
            }
            _ => None,
        }
    }
}

fn named_reader(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
) -> Option<RetainedReader> {
    let mut bound = 0;
    let mut callees = Vec::new();
    for _ in 0..32 {
        let node = source.node(origin);
        if node.lift_mode.is_some()
            || node.callee_type.is_some()
            || node.table_schema != source.instance_schema(&node.ty)
        {
            return None;
        }
        callees.push(origin);
        match &node.kind {
            ExprKind::Reference(Target::Symbol(symbol)) => {
                let body = bindings.callable_body(*symbol)?;
                let descriptor = source.callable_descriptor(body)?;
                return signature_instance_in(Some(source), &descriptor.declared, &node.ty)
                    .then_some(RetainedReader {
                        body,
                        bound,
                        callees,
                    });
            }
            ExprKind::Load(symbol) => {
                let next = bindings.immutable_value(*symbol)?;
                if !signature_instance_in(Some(source), &source.node(next).ty, &node.ty) {
                    return None;
                }
                origin = next;
            }
            ExprKind::Call(Target::Builtin(CoreOp::Apply), args) => {
                let &[callee, operand] = args.as_slice() else {
                    return None;
                };
                let Type::Fun(input, output) = &source.node(callee).ty else {
                    return None;
                };
                if !closed_type(input)
                    || !equivalent_type(input, &source.node(operand).ty)
                    || !equivalent_type(output, &node.ty)
                {
                    return None;
                }
                bound += 1;
                origin = callee;
            }
            _ => return None,
        }
    }
    None
}

fn after_prefix(mut ty: &Type, bound: usize) -> Option<&Type> {
    for _ in 0..bound {
        let Type::Fun(_, result) = ty else {
            return None;
        };
        ty = result;
    }
    Some(ty)
}
