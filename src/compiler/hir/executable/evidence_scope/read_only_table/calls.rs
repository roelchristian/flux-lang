//! Checked saturated calls and bounded prefixes of named readers.
use super::*;

pub(in crate::compiler::hir::executable::evidence_scope) struct ReaderCall {
    pub(in crate::compiler::hir::executable::evidence_scope) arguments: Vec<ExprId>,
    pub(in crate::compiler::hir::executable::evidence_scope) values: Vec<ExprId>,
}

struct RetainedReader {
    body: ExprId,
    prefixes: Vec<ExprId>,
    values: Vec<ExprId>,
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
        if self.direct_bodies.is_empty()
            || !closed_type(&node.ty)
            || node.table_schema != source.instance_schema(&node.ty)
            || node.lift_mode.is_some()
        {
            return None;
        }
        match &node.kind {
            ExprKind::Call(Target::Symbol(symbol), args) => {
                let body = bindings.callable_body(*symbol)?;
                let descriptor = source.callable_descriptor(body)?;
                let slots = self.direct_bodies.get(&body)?;
                if descriptor.formals.len() != args.len()
                    || !table_operand::checked_arguments_with(
                        source,
                        origin,
                        &descriptor.declared,
                        args,
                        |_, _| true,
                    )
                {
                    return None;
                }
                Some(ReaderCall {
                    arguments: symbolic_arguments(source, slots, args.iter().copied(), verified)?,
                    values: Vec::new(),
                })
            }
            ExprKind::Call(Target::Builtin(apply @ (CoreOp::Apply | CoreOp::ApplyTuple)), args) => {
                let [callee, operand] = args.as_slice() else {
                    return None;
                };
                if node.callee_type.is_some() {
                    return None;
                }
                let mut reader = named_reader(source, bindings, *callee)?;
                let descriptor = source.callable_descriptor(reader.body)?;
                let slots = self.direct_bodies.get(&reader.body)?;
                let supplied = if *apply == CoreOp::ApplyTuple {
                    reader.values.push(*operand);
                    authored_tuple(source, *operand)?
                } else {
                    std::slice::from_ref(operand)
                };
                let bound = reader.prefixes.len();
                let signature = &source.node(*callee).ty;
                let residual = after_prefix(&descriptor.declared, bound)?;
                if descriptor.formals.len() != bound + supplied.len()
                    || !signature_instance_in(Some(source), residual, signature)
                    || !equivalent_type(apply_signature(source, signature, supplied)?, &node.ty)
                {
                    return None;
                }
                let symbolic_prefix = reader
                    .prefixes
                    .iter()
                    .any(|&operand| !closed_type(&source.node(operand).ty));
                if (*apply == CoreOp::ApplyTuple || symbolic_prefix)
                    && !node.ty.frame_free()
                    && !self.returned.closed_factory(reader.body)
                {
                    return None;
                }
                let actuals = reader
                    .prefixes
                    .into_iter()
                    .rev()
                    .chain(supplied.iter().copied());
                Some(ReaderCall {
                    arguments: symbolic_arguments(source, slots, actuals, verified)?,
                    values: reader.values,
                })
            }
            _ => None,
        }
    }
}

fn symbolic_arguments(
    source: &HirProgram,
    slots: &[usize],
    actuals: impl Iterator<Item = ExprId>,
    verified: impl Fn(ExprId) -> bool,
) -> Option<Vec<ExprId>> {
    let mut arguments = Vec::new();
    for (slot, operand) in actuals.enumerate() {
        let ty = &source.node(operand).ty;
        if closed_type(ty) {
            continue;
        }
        if slots.binary_search(&slot).is_err() || !fixed_symbolic_table(ty) || !verified(operand) {
            return None;
        }
        arguments.push(operand);
    }
    (!arguments.is_empty()).then_some(arguments)
}

fn authored_tuple(source: &HirProgram, origin: ExprId) -> Option<&[ExprId]> {
    let node = source.node(origin);
    let (ExprKind::Tuple(items), Type::Tuple(types)) = (&node.kind, &node.ty) else {
        return None;
    };
    (items.len() >= 2
        && items.len() == types.len()
        && node.lift_mode.is_none()
        && node.callee_type.is_none()
        && node.table_schema.is_none()
        && items
            .iter()
            .zip(types)
            .all(|(&item, ty)| &source.node(item).ty == ty))
    .then_some(items.as_slice())
}

fn apply_signature<'a>(
    source: &HirProgram,
    mut ty: &'a Type,
    operands: &[ExprId],
) -> Option<&'a Type> {
    for &operand in operands {
        let Type::Fun(input, output) = ty else {
            return None;
        };
        if !equivalent_type(input, &source.node(operand).ty) {
            return None;
        }
        ty = output;
    }
    Some(ty)
}

fn named_reader(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
) -> Option<RetainedReader> {
    let mut prefixes = Vec::new();
    let mut values = Vec::new();
    let mut retained = false;
    for _ in 0..32 {
        let node = source.node(origin);
        if node.lift_mode.is_some()
            || node.callee_type.is_some()
            || node.table_schema != source.instance_schema(&node.ty)
        {
            return None;
        }
        values.push(origin);
        match &node.kind {
            ExprKind::Reference(Target::Symbol(symbol)) => {
                let body = bindings.callable_body(*symbol)?;
                let descriptor = source.callable_descriptor(body)?;
                return signature_instance_in(Some(source), &descriptor.declared, &node.ty)
                    .then_some(RetainedReader {
                        body,
                        prefixes,
                        values,
                    });
            }
            ExprKind::Load(symbol) => {
                let next = bindings.immutable_value(*symbol)?;
                if !signature_instance_in(Some(source), &source.node(next).ty, &node.ty) {
                    return None;
                }
                // A symbolic argument can remain inside an immediate callee
                // chain. Following a binding is only permitted for closed prefixes.
                retained = true;
                origin = next;
            }
            ExprKind::Call(Target::Builtin(CoreOp::Apply), args) => {
                let &[callee, operand] = args.as_slice() else {
                    return None;
                };
                let Type::Fun(input, output) = &source.node(callee).ty else {
                    return None;
                };
                if retained && !closed_type(input)
                    || !equivalent_type(input, &source.node(operand).ty)
                    || !equivalent_type(output, &node.ty)
                {
                    return None;
                }
                prefixes.push(operand);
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
