//! Structural admission checks for stand-alone typed HIR.
mod capabilities;
mod captures;
mod contextual;
mod kinds;
mod lexical;
mod nominal_dependencies;
mod nominal_functors;
mod nominal_structures;
mod operations;
mod ordered_effects;
pub(super) use ordered_effects::native_shape as ordered_native_shape;
pub(super) mod records;
mod streams;
use super::{
    ConstructorDef, CoreOp, Definition, ExprId, ExprKind, HirProgram, Pattern, Span, Step,
    TableSchema, Target, Type, ValuePattern, ValuePatternKind,
};
use crate::{
    builtins,
    core::MAX_SEQUENCE_PATTERN_PREFIX,
    diagnostic::{Category, Diagnostic},
    types::Prim,
    Error,
};
use crate::{core::operation::Operation, resolve::SymbolId};
pub(super) use capabilities::{closed_capability, closed_table_equality, same_head};
use contextual::uses_contextual_signature;
pub(super) use contextual::{abstract_contextual_signature, contextual_signature};
use lexical::validate_lexical_ownership;
pub(super) use nominal_functors::nominal_method_arrow;
pub(super) use nominal_structures::{authored_structure_arrow, authored_structure_method};
pub(super) use operations::{algebra_signature, dense_signature, mathesis_signature};
use operations::{
    complex_arithmetic_signature, is_complex_arithmetic, is_new_dense_operation, layout_matches,
    relational_same, structured_signature, text_monoid_signature,
};
use std::collections::{HashMap, HashSet};

pub(super) fn deferred_signature(
    program: Option<&HirProgram>,
    operation: CoreOp,
    inputs: &[&Type],
    output: &Type,
) -> bool {
    let span = Span::default();
    if operation.lazy_stream() {
        streams::signature(operation, inputs, output, span).is_ok()
    } else {
        operation.deferred_query()
            && program.is_some_and(|program| {
                structured_signature(program, operation, inputs, output, span).is_ok()
            })
    }
}

pub(super) fn checked_dense_binding(width: &super::ExprNode, source: &Type, output: &Type) -> bool {
    let count = match &width.kind {
        ExprKind::Literal(super::Literal::Numeric(raw)) => {
            raw.strip_suffix('n').and_then(|n| n.parse::<usize>().ok())
        }
        _ => None,
    };
    width.ty == Type::Prim(Prim::N)
        && count.is_some_and(|n| crate::core::shape::VECTOR_BIND_WIDTH.contains(&n))
        && match (output, source) {
            (Type::Never, Type::Never) => true,
            (Type::Tuple(fields), input) => {
                Some(fields.len()) == count
                    && input
                        .array_element()
                        .is_some_and(|item| fields.iter().all(|cell| relational_same(cell, item)))
            }
            _ => false,
        }
}

pub(super) fn checked_tensor_signature(op: CoreOp, inputs: &[&Type], output: &Type) -> bool {
    if matches!(
        op,
        CoreOp::ArraySumAxis
            | CoreOp::ArraySumAxes
            | CoreOp::ArrayAt
            | CoreOp::ArrayAxes
            | CoreOp::ArrayDiag
            | CoreOp::ArrayReshape
            | CoreOp::ArrayReduce
            | CoreOp::ArrayFold
            | CoreOp::ArrayScan
            | CoreOp::ArrayScanAxis
            | CoreOp::ArrayInclusiveScanAxis
            | CoreOp::Reduce
            | CoreOp::Fold
            | CoreOp::Scan
    ) {
        return *output != Type::Never
            && operations::dense_signature(op, inputs, output, Span::default()).is_ok();
    }
    operations::tensor_signature(op, inputs, output) == Some(true)
}

fn invalid(span: Span, detail: impl Into<String>) -> Error {
    Diagnostic::new(Category::InvalidHir, span, detail).into_error()
}

fn edge(id: ExprId, limit: usize, span: Span) -> Result<(), Error> {
    if id.0 >= limit {
        return Err(invalid(
            span,
            format!("invalid HIR expression reference {}", id.0),
        ));
    }
    Ok(())
}

fn introduce(symbols: &mut HashSet<SymbolId>, id: SymbolId, span: Span) -> Result<(), Error> {
    if !symbols.insert(id) {
        return Err(invalid(span, format!("duplicate HIR binding {}", id.0)));
    }
    Ok(())
}

fn definition(
    p: &HirProgram,
    def: &Definition,
    limit: usize,
    symbols: &mut HashSet<SymbolId>,
    callables: &mut HashMap<SymbolId, usize>,
) -> Result<(), Error> {
    edge(def.body, limit, def.span)?;
    introduce(symbols, def.symbol, def.span)?;
    if def.scheme.ty.contains_abstract_constructor() {
        let bad = || invalid(def.span, "invalid constructor-polymorphic HIR declaration");
        let ty = &def.scheme.ty;
        let mut heads = HashSet::new();
        ty.visit(|node| {
            if let Some(id) = node.constructor_variable_id() {
                heads.insert(id);
            }
        });
        // Row and ordinary substitutions occupy disjoint spaces even when
        // untrusted HIR tries to reuse a raw identifier.
        if ty
            .find_map(|node| match node {
                Type::Var(id) if heads.contains(id) => Some(()),
                Type::Record(row) if row.tail.is_some_and(|id| heads.contains(&id)) => Some(()),
                _ => None,
            })
            .is_some()
        {
            return Err(bad());
        }
        let mut result = ty;
        for _ in &def.formals {
            let Type::Fun(_, out) = result else {
                return Err(bad());
            };
            result = out;
        }
        let body = &p.node(def.body).ty;
        if *body != Type::Never && !relational_same(body, result) {
            return Err(bad());
        }
    }
    if let Some(contract) = p.shape_contracts(def.symbol) {
        let bad = || invalid(def.span, "invalid HIR array shape input contract");
        if contract.inputs.len() != def.formals.len()
            || (contract.inputs.iter().all(Option::is_none) && contract.output.is_none())
        {
            return Err(bad());
        }
        let mut ty = &def.scheme.ty;
        for input in &contract.inputs {
            let Type::Fun(arg, rest) = ty else {
                return Err(bad());
            };
            if input
                .as_ref()
                .is_some_and(|input| !valid_shape(input, arg, 0, false))
            {
                return Err(bad());
            }
            ty = rest;
        }
        if contract.broadcast.is_some() && contract.output.is_none() {
            return Err(bad());
        }
        if let Some(output) = &contract.output {
            let known = crate::core::shape::unconditional_slots(&contract.inputs);
            let mut frames = crate::core::shape::unconditional_frames(&contract.inputs);
            if def.formals.is_empty()
                || !valid_shape(output, ty, 0, true)
                || !output.requires_return_check()
                || !contract.broadcast.is_none_or(|relation| {
                    relation.derive_slot(&mut frames) && output.uses_frame(relation.output)
                })
                || !output.frames_guaranteed(&frames)
                || !output.slots_guaranteed(&known)
            {
                return Err(invalid(
                    def.span,
                    "invalid HIR computed array result contract or frame",
                ));
            }
        }
    }
    if !def.formals.is_empty() {
        callables.insert(def.symbol, def.formals.len());
    }
    for &formal in &def.formals {
        introduce(symbols, formal, def.span)?;
    }
    Ok(())
}

fn valid_shape(
    input: &crate::core::shape::Refinement,
    ty: &Type,
    depth: usize,
    computed: bool,
) -> bool {
    use crate::core::shape::{
        Dimension, FrameId, Refinement, MAX_FRAMES, MAX_RANK, MAX_VARIABLES, MAX_WRAPPER_DEPTH,
    };

    if depth > MAX_WRAPPER_DEPTH {
        return false;
    }
    match (input, ty) {
        (Refinement::Array(dims) | Refinement::FramedArray(_, dims), ty) => {
            (!matches!(input, Refinement::FramedArray(FrameId(i), _) if *i >= MAX_FRAMES))
                && (computed || depth == 0 || !input.framed())
                && ty.array_element().is_some()
                && dims.len() <= MAX_RANK
                && dims.iter().all(|d| match d {
                    Dimension::Slot(i) => *i < MAX_VARIABLES,
                    Dimension::Computed(op, a, b) => {
                        computed && Dimension::valid_computation(*op, a, b)
                    }
                    _ => true,
                })
        }
        (Refinement::Optional(inner), Type::Optional(ty)) => {
            valid_shape(inner, ty, depth + 1, computed)
        }
        (Refinement::Result { success, failure }, Type::Result(ok, err)) => {
            (success.is_some() || failure.is_some())
                && success
                    .as_deref()
                    .is_none_or(|shape| valid_shape(shape, ok, depth + 1, computed))
                && failure
                    .as_deref()
                    .is_none_or(|shape| valid_shape(shape, err, depth + 1, computed))
        }
        _ => false,
    }
}

fn constructor(p: &HirProgram, id: SymbolId, span: Span) -> Result<&ConstructorDef, Error> {
    p.constructors
        .get(&id)
        .ok_or_else(|| invalid(span, format!("unknown HIR constructor {}", id.0)))
}

enum SymbolUse {
    Load,
    Reference,
    Call(usize),
}

fn check_arity(expected: usize, received: usize, span: Span) -> Result<(), Error> {
    if expected != received {
        return Err(invalid(
            span,
            format!("HIR target expects {expected} operand(s)"),
        ));
    }
    Ok(())
}

fn declared_scalar_signature(scheme: &crate::types::Scheme, arity: usize) -> bool {
    let scalar = |ty: &Type| {
        matches!(ty, Type::Prim(_))
            || (matches!(ty, Type::Var(_))
                && scheme
                    .constraints
                    .iter()
                    .any(|c| c.ty == *ty && c.class.entails(crate::types::Class::Num)))
    };
    let mut rest = &scheme.ty;
    for _ in 0..arity {
        let Type::Fun(input, tail) = rest else {
            return false;
        };
        if !scalar(input) {
            return false;
        }
        rest = tail;
    }
    scalar(rest)
}

/// Independently check the unlifted callable and its one-level pointwise
/// application. A forged witness cannot change the callee's signature or
/// reinterpret an action, an aggregate or a residual function as a scalar.
fn scalar_lift_signature(
    p: &HirProgram,
    capabilities: &capabilities::CheckedCapabilities<'_>,
    target: &Target,
    args: &[ExprId],
    node: &super::ExprNode,
) -> Result<(), Error> {
    let bad = || invalid(node.span, "invalid HIR scalar lifting signature");
    let sig = node.callee_type.as_ref().ok_or_else(bad)?;
    let check_scalar = |ty: &Type| match ty {
        Type::Prim(_) => Ok(()),
        Type::Var(_) => capabilities.require(crate::types::Class::Num, ty, node.span),
        _ => Err(bad()),
    };
    let mut result = sig;
    let mut inputs = Vec::with_capacity(args.len());
    let mut sequence = false;
    let mut dense = false;
    let mut bottom = false;
    for arg in args {
        let Type::Fun(formal, tail) = result else {
            return Err(bad());
        };
        check_scalar(formal)?;
        let scalar = match &p.node(*arg).ty {
            Type::Never => {
                bottom = true;
                formal.as_ref()
            }
            Type::Seq(item) => {
                sequence = true;
                item.as_ref()
            }
            ty if ty.array_element().is_some() => {
                dense = true;
                ty.array_element().expect("known dense input")
            }
            ty => ty,
        };
        if scalar != formal.as_ref() {
            return Err(bad());
        }
        result = tail;
        inputs.push(formal.as_ref());
    }
    if sequence == dense {
        return Err(bad());
    }
    check_scalar(result)?;
    match target {
        // An unconstrained declaration is not made scalar by forging a
        // primitive instance. Check the declaration separately from the
        // checked instance verified by capabilities::visit.
        Target::Symbol(id)
            if capabilities
                .declared_scheme(*id)
                .is_some_and(|scheme| declared_scalar_signature(scheme, args.len())) => {}
        Target::Builtin(op) => {
            let spec = builtins::for_operation(*op).ok_or_else(bad)?;
            if !spec.algebra_signature().is_some_and(|sig| sig.complex()) {
                return Err(bad());
            }
            algebra_signature(spec, &inputs, result, node.span)?;
        }
        _ => return Err(bad()),
    }
    let output = match &node.ty {
        Type::Never if bottom => return Ok(()),
        Type::Seq(item) if sequence && !bottom => Some(item.as_ref()),
        ty if dense && !bottom => ty.array_element(),
        _ => None,
    };
    if output != Some(result) {
        return Err(bad());
    }
    Ok(())
}

fn target(
    p: &HirProgram,
    target: &Target,
    arity: Option<usize>,
    span: Span,
    references: &mut Vec<(SymbolId, Span, SymbolUse)>,
) -> Result<(), Error> {
    let expected = match target {
        Target::Builtin(op) => {
            if op.context_alias() {
                return Err(invalid(
                    span,
                    "HIR contextual alias requires a concrete identity",
                ));
            }
            builtins::for_operation(*op)
                .ok_or_else(|| invalid(span, format!("unregistered HIR builtin {op:?}")))?
                .arity
        }
        Target::OrderedContext(op, owner) => {
            if !matches!(op, CoreOp::ContextTraverse | CoreOp::ContextCollect)
                || !p.ordered_effects.contains_key(owner)
            {
                return Err(invalid(span, "invalid checked ordered traversal target"));
            }
            if *op == CoreOp::ContextTraverse {
                2
            } else {
                1
            }
        }
        Target::Contextual(op, _) => {
            crate::core::operation::ContextForm::evidence_form(*op)
                .ok_or_else(|| invalid(span, "invalid HIR contextual witness operation"))?;
            builtins::for_operation(*op)
                .ok_or_else(|| invalid(span, "unregistered HIR contextual witness operation"))?
                .arity
        }
        Target::Projection(_) => 1,
        Target::NominalContext(role, _) => role.arity(),
        Target::Constructor(id) => constructor(p, *id, span)?.payload.len(),
        Target::Symbol(id) => {
            references.push((
                *id,
                span,
                arity.map_or(SymbolUse::Reference, SymbolUse::Call),
            ));
            return Ok(());
        }
    };
    if arity.is_none()
        && (expected == 0
            || matches!(
                target,
                Target::Builtin(
                    CoreOp::Apply
                        | CoreOp::ApplyTuple
                        | CoreOp::Execute
                        | CoreOp::Default
                        | CoreOp::ComprehensionDictionary
                        | CoreOp::ComprehensionRows
                        | CoreOp::ComprehensionEntries
                        | CoreOp::SequenceZipProduct
                        | CoreOp::SequenceCartesianProduct
                        | CoreOp::InclusiveScan
                        | CoreOp::ArrayInclusiveScanAxis
                        | CoreOp::RenderScalar
                        | CoreOp::RenderFormat
                )
            ))
    {
        return Err(invalid(
            span,
            "invalid HIR reference to a special or nullary operation",
        ));
    }
    if let Some(received) = arity {
        check_arity(expected, received, span)?;
    }
    Ok(())
}

fn pattern_binders(
    p: &HirProgram,
    pattern: &ValuePattern,
    mut binder: impl FnMut(SymbolId, Span) -> Result<(), Error>,
) -> Result<bool, Error> {
    use ValuePatternKind::*;
    let mut contains_sequence = false;
    let mut stack = vec![(pattern, 0)];
    while let Some((node, depth)) = stack.pop() {
        if depth >= 256 || node.span.start > node.span.end {
            return Err(invalid(
                Span::at(node.span.start),
                "invalid HIR pattern depth or span",
            ));
        }
        match &node.kind {
            Bind(symbol) => binder(*symbol, node.span)?,
            Constructor(id, fields) => {
                if constructor(p, *id, node.span)?.payload.len() != fields.len() {
                    return Err(invalid(node.span, "invalid HIR match constructor arity"));
                }
                stack.extend(fields.iter().rev().map(|n| (n, depth + 1)));
            }
            Tuple(parts) => stack.extend(parts.iter().rev().map(|n| (n, depth + 1))),
            Record(parts) => {
                let mut names = HashSet::new();
                for (name, field) in parts.iter().rev() {
                    if !names.insert(&**name) {
                        return Err(invalid(node.span, "duplicate HIR match record field"));
                    }
                    stack.push((field, depth + 1));
                }
            }
            Sequence { prefix, rest } => {
                contains_sequence = true;
                if prefix.len() > MAX_SEQUENCE_PATTERN_PREFIX
                    || (prefix.is_empty() && rest.is_some())
                {
                    return Err(invalid(node.span, "invalid HIR sequence pattern prefix"));
                }
                if let Some(rest) = rest {
                    if !matches!(rest.kind, Bind(_) | Wildcard) {
                        return Err(invalid(rest.span, "invalid HIR sequence rest pattern"));
                    }
                    stack.push((rest, depth + 1));
                }
                stack.extend(prefix.iter().rev().map(|part| (part, depth + 1)));
            }
            Optional(Some(payload)) => stack.push((payload, depth + 1)),
            Optional(None) | Wildcard | Bool(_) | Unit => {}
        }
    }
    Ok(contains_sequence)
}

/// Validate sequence witnesses against the checked subject type, resolving
/// nominal record and constructor payload templates from their ordered arguments.
fn sequence_pattern_types(
    program: &HirProgram,
    pattern: &ValuePattern,
    subject: &Type,
) -> Result<(), Error> {
    use ValuePatternKind::*;
    let mut pending = vec![(pattern, subject.clone())];
    while let Some((pattern, ty)) = pending.pop() {
        if ty == Type::Never {
            continue;
        }
        match (&pattern.kind, ty) {
            (Sequence { prefix, .. }, Type::Seq(item)) => {
                pending.extend(prefix.iter().rev().map(|part| (part, (*item).clone())));
            }
            (Sequence { .. }, _) => {
                return Err(invalid(
                    pattern.span,
                    "HIR sequence pattern needs a sequence subject",
                ));
            }
            (Tuple(parts), Type::Tuple(fields)) if parts.len() == fields.len() => {
                pending.extend(parts.iter().zip(fields).rev());
            }
            (Tuple(_), _) => {
                return Err(invalid(
                    pattern.span,
                    "invalid HIR nested sequence pattern tuple subject",
                ));
            }
            (Optional(Some(part)), Type::Optional(inner)) => {
                pending.push((part, *inner));
            }
            (Optional(Some(_)), _) => {
                return Err(invalid(
                    pattern.span,
                    "invalid HIR nested sequence pattern optional subject",
                ));
            }
            (Record(parts), ty) => {
                let row = match ty {
                    Type::Record(row) => Some(row),
                    _ => program.nominal_row(&ty),
                };
                let row = row.ok_or_else(|| {
                    invalid(
                        pattern.span,
                        "invalid HIR nested sequence pattern record subject",
                    )
                })?;
                for (name, part) in parts.iter().rev() {
                    let (_, ty) = row
                        .fields
                        .iter()
                        .find(|(field, _)| field == &**name)
                        .ok_or_else(|| {
                            invalid(
                                part.span,
                                "missing HIR nested sequence pattern record field",
                            )
                        })?;
                    pending.push((part, ty.clone()));
                }
            }
            (Constructor(id, parts), ty) => {
                let constructor = constructor(program, *id, pattern.span)?;
                let params = program
                    .constructor_parameters
                    .get(id)
                    .map_or(&[][..], Vec::as_slice);
                let fields = ty
                    .nominal_parts()
                    .filter(|(owner, _)| *owner == &constructor.owner)
                    .and_then(|(_, args)| {
                        Type::instantiate_templates(&constructor.payload, params, args)
                    })
                    .ok_or_else(|| {
                        invalid(pattern.span, "invalid HIR match constructor subject type")
                    })?;
                pending.extend(parts.iter().zip(fields).rev());
            }
            _ => {}
        }
    }
    Ok(())
}

/// Strict executable images independently check value constraints on user
/// references and calls before using the resulting types for inline dispatch.
pub(super) fn scalar_callable_instances(p: &HirProgram) -> Result<(), Error> {
    let capabilities = capabilities::CheckedCapabilities::new(p);
    if capabilities.definitions().values().any(|def| {
        def.scheme.constraints.iter().any(|constraint| {
            matches!(
                constraint.class,
                crate::types::Class::Num
                    | crate::types::Class::Ord
                    | crate::types::Class::Hash
                    | crate::types::Class::Eq
            )
        })
    }) {
        for (i, node) in p.arena.iter().enumerate() {
            capabilities.visit(i, node, true)?;
        }
        validate_lexical_ownership(p, &capabilities)?;
    }
    Ok(())
}

/// Validate the arena and witnesses before executing external or newly lowered
/// HIR. This checks structural integrity, not source typing or effect inference.
pub fn validate(p: &HirProgram) -> Result<(), Error> {
    // Discard the previous executable generation before any validation can fail.
    p.vm_plan.clear();
    *p.record_slots.borrow_mut() = None;
    // Public raw HIR may have been edited since its last successful check.
    *p.callable_descriptors.borrow_mut() = None;
    *p.lexical_slots.borrow_mut() = None;
    ordered_effects::catalogue(p)?;
    *p.root_captures.borrow_mut() = None;
    *p.precise_captures.borrow_mut() = None;
    *p.early_callables.borrow_mut() = None;
    if let Some(entry) = p.entry {
        edge(entry, p.arena.len(), Span::default())?;
    }
    let mut bindings = HashSet::new();
    let mut callables = HashMap::new();
    for (&id, def) in &p.constructors {
        if id != def.id {
            return Err(invalid(
                Span::default(),
                "HIR constructor identity disagrees with its key",
            ));
        }
        introduce(&mut bindings, id, Span::default())?;
    }
    for ((owner, name), id) in &p.standard_constructors {
        let def = constructor(p, *id, Span::default())?;
        if def.owner.name != *owner || &*def.name != name {
            return Err(invalid(
                Span::default(),
                "invalid standard HIR constructor identity",
            ));
        }
    }
    for d in p.groups.iter().flatten() {
        definition(p, d, p.arena.len(), &mut bindings, &mut callables)?;
    }
    let capabilities = capabilities::CheckedCapabilities::new(p);
    kinds::templates(&capabilities)?;
    for def in p.groups.iter().flatten() {
        kinds::value(&capabilities, &def.scheme.ty, def.span)?;
    }
    let mut references = Vec::new();
    let mut source_ids = HashSet::new();
    let mut boundaries = HashSet::new();
    let mut escapes = Vec::new();
    for (i, node) in p.arena.iter().enumerate() {
        let at = node.span;
        kinds::value(&capabilities, &node.ty, at)?;
        if let Some(ty) = &node.callee_type {
            kinds::value(&capabilities, ty, at)?;
        }
        if let ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } = &node.kind {
            for step in steps {
                if let Step::Define(def) = step {
                    kinds::value(&capabilities, &def.scheme.ty, def.span)?;
                }
            }
        }
        capabilities.visit(i, node, false)?;
        if !source_ids.insert(node.source_id) {
            return Err(invalid(at, "duplicate HIR source occurrence identity"));
        }
        if at.start > at.end {
            return Err(invalid(Span::at(at.start), "inverted HIR source span"));
        }
        if node.ty.lens_parts().is_some()
            && matches!(
                &node.kind,
                ExprKind::Literal(_)
                    | ExprKind::Reference(_)
                    | ExprKind::Tuple(_)
                    | ExprKind::Sequence(_)
                    | ExprKind::Record(_)
                    | ExprKind::Closure { .. }
                    | ExprKind::Block {
                        suspended: true,
                        ..
                    }
            )
        {
            return Err(invalid(at, "invalid HIR value constructor for opaque lens"));
        }
        let child = |id| edge(id, i, at);
        let expected_lift = match &node.kind {
            ExprKind::Call(Target::Builtin(op), operands) => {
                if let Some(arity) = op.lift_arity() {
                    for &operand in operands {
                        child(operand)?;
                    }
                    check_arity(arity, operands.len(), at)?;
                    super::lift_for_call(*op, operands, &p.arena, &node.ty)
                        .map_err(|reason| invalid(at, reason))?
                } else {
                    None
                }
            }
            _ => None,
        };
        if node.lift_mode != expected_lift {
            return Err(invalid(
                at,
                "HIR lifting evidence disagrees with operand shape",
            ));
        }
        // No witness is required for an open/generic layout: callable
        // instantiation supplies it from the checked concrete result.
        if !layout_matches(p, &node.ty, node.table_schema.as_deref()) {
            return Err(invalid(at, "HIR table layout disagrees with checked type"));
        }
        if matches!(
            node.kind,
            ExprKind::Call(
                Target::Builtin(
                    CoreOp::Add
                        | CoreOp::Sub
                        | CoreOp::Mul
                        | CoreOp::Div
                        | CoreOp::Quotient
                        | CoreOp::Remainder
                        | CoreOp::Pow
                        | CoreOp::Negate
                        | CoreOp::Abs
                ),
                _
            )
        ) {
            let text = matches!(node.kind, ExprKind::Call(Target::Builtin(CoreOp::Add), _))
                && node.ty == Type::Prim(Prim::S);
            let valid_witness = if text {
                matches!(&node.evidence, Some(Operation::Builtin(name)) if name == "+")
            } else {
                matches!(node.evidence, Some(Operation::Numeric { .. }))
            };
            if !valid_witness {
                return Err(invalid(at, "missing HIR arithmetic witness"));
            }
        }
        if let Some(Operation::Numeric { operator, result }) = &node.evidence {
            let expected = builtins::lookup(operator).and_then(|op| op.op);
            if !matches!(&node.kind, ExprKind::Call(Target::Builtin(op), _) if Some(*op) == expected)
                || result != &node.ty
            {
                return Err(invalid(
                    at,
                    "HIR numeric witness disagrees with the checked call",
                ));
            }
        }
        if matches!(&node.evidence, Some(Operation::ScalarLift))
            && !matches!(&node.kind, ExprKind::Call(..))
        {
            return Err(invalid(at, "scalar lifting requires a direct call"));
        }
        match &node.kind {
            ExprKind::Literal(_) => {}
            ExprKind::Load(id) => references.push((*id, at, SymbolUse::Load)),
            ExprKind::Reference(t) => {
                target(p, t, None, at, &mut references)?;
                if let Target::Constructor(id) = t {
                    kinds::variant(p, *id, None, &node.ty, at)?;
                }
                if let Target::NominalContext(role, method) = t {
                    nominal_functors::reference(&capabilities, *role, *method, &node.ty, at)?;
                }
                if let Target::OrderedContext(op, owner) = t {
                    let arity = if *op == CoreOp::ContextTraverse { 2 } else { 1 };
                    let mut remaining = &node.ty;
                    let mut inputs = Vec::with_capacity(arity);
                    for _ in 0..arity {
                        let Type::Fun(input, tail) = remaining else {
                            return Err(invalid(at, "invalid checked ordered traversal reference"));
                        };
                        inputs.push(input.as_ref());
                        remaining = tail;
                    }
                    ordered_effects::signature(&capabilities, *op, owner, &inputs, remaining, at)?;
                }
                if let Target::Contextual(op, head) = t {
                    let arity = builtins::for_operation(*op)
                        .expect("validated contextual target")
                        .arity;
                    let mut inputs = Vec::with_capacity(arity);
                    let mut output = &node.ty;
                    for _ in 0..arity {
                        let Type::Fun(arg, tail) = output else {
                            return Err(invalid(
                                at,
                                "incomplete HIR constructor-evidence callable type",
                            ));
                        };
                        inputs.push(arg.as_ref());
                        output = tail;
                    }
                    let class = if nominal_structures::signature(
                        &capabilities,
                        *op,
                        Some(*head),
                        &inputs,
                        output,
                        at,
                    )? {
                        crate::types::Class::TraversalEffect
                    } else {
                        abstract_contextual_signature(*op, *head, &inputs, output, at)?
                    };
                    capabilities.structure(*op, &inputs, output, at)?;
                    capabilities.require(
                        class,
                        &crate::types::Class::constructor_obligation(*head),
                        at,
                    )?;
                }
                if let Target::Builtin(op) = t {
                    if matches!(op, CoreOp::ArrayGet | CoreOp::ArrayBindVector) {
                        return Err(invalid(
                            at,
                            if *op == CoreOp::ArrayGet {
                                "arr.get requires a direct call; use a shaped wrapper for first-class access"
                            } else {
                                "dense binding requires a direct call"
                            },
                        ));
                    }
                    let spec = builtins::for_operation(*op).expect("validated target");
                    if capabilities::has_class_contract(*op) {
                        capabilities.reference(*op, spec.arity, &node.ty, at)?;
                    }
                    let mathesis = spec.math_signature().is_some();
                    let algebra = spec.algebra_signature().is_some();
                    if *op == CoreOp::ToComplex {
                        let Type::Fun(input, output) = &node.ty else {
                            return Err(invalid(at, "incomplete HIR :cx callable type"));
                        };
                        operations::complex_conversion_signature(&capabilities, input, output, at)?;
                    }
                    let complex = is_complex_arithmetic(*op)
                        && node
                            .ty
                            .find_map(|t| matches!(t, Type::Prim(Prim::Cx)).then_some(()))
                            .is_some();
                    let text_monoid = matches!(op, CoreOp::Add | CoreOp::Sum)
                        && node
                            .ty
                            .find_map(|t| matches!(t, Type::Prim(Prim::S)).then_some(()))
                            .is_some();
                    let structured = op.deferred_query()
                        || op.structured_io()
                        || matches!(op, CoreOp::ClockNow | CoreOp::ClockMonotonic);
                    let contextual = uses_contextual_signature(*op);
                    if op.lazy_stream()
                        || op.record_operation()
                        || is_new_dense_operation(*op)
                        || mathesis
                        || algebra
                        || complex
                        || text_monoid
                        || structured
                        || contextual
                    {
                        let mut output = &node.ty;
                        let mut inputs = Vec::with_capacity(spec.arity);
                        for _ in 0..spec.arity {
                            let Type::Fun(input, next) = output else {
                                return Err(invalid(
                                    at,
                                    if contextual {
                                        "incomplete HIR contextual callable type"
                                    } else if structured {
                                        "incomplete HIR relational or structured I/O callable type"
                                    } else if mathesis {
                                        "incomplete HIR Mathesis callable type"
                                    } else if algebra || complex {
                                        "incomplete HIR Algebra callable type"
                                    } else if text_monoid {
                                        "incomplete HIR string monoid callable type"
                                    } else {
                                        "incomplete HIR dense-array callable type"
                                    },
                                ));
                            };
                            inputs.push(input.as_ref());
                            output = next;
                        }
                        if *op == CoreOp::Map {
                            nominal_functors::reject_native_fallback(p, &inputs, output, at)?;
                        }
                        if op.lazy_stream() {
                            streams::signature(*op, &inputs, output, at)?;
                        } else if op.record_operation() {
                            records::signature(p, *op, &inputs, output, None, at)?;
                        } else if mathesis {
                            mathesis_signature(spec, &inputs, output, at)?;
                        } else if algebra {
                            algebra_signature(spec, &inputs, output, at)?;
                        } else if complex {
                            complex_arithmetic_signature(*op, [inputs[0], inputs[1]], output, at)?;
                        } else if text_monoid {
                            text_monoid_signature(*op, &inputs, output, at)?;
                        } else if contextual {
                            if !nominal_structures::signature(
                                &capabilities,
                                *op,
                                None,
                                &inputs,
                                output,
                                at,
                            )? {
                                contextual_signature(*op, &inputs, output, at)?;
                            }
                            capabilities.structure(*op, &inputs, output, at)?;
                        } else if structured {
                            structured_signature(p, *op, &inputs, output, at)?;
                        } else {
                            dense_signature(*op, &inputs, output, at)?;
                        }
                    }
                }
            }
            ExprKind::Call(t, ids) => {
                target(p, t, Some(ids.len()), at, &mut references)?;
                for &id in ids {
                    child(id)?;
                }
                if matches!(&node.evidence, Some(Operation::ScalarLift)) {
                    scalar_lift_signature(p, &capabilities, t, ids, node)?;
                    continue;
                }
                if let Target::Symbol(id) = t {
                    // Removing the lift witness must not make a collection
                    // argument admissible to a checked scalar-only callee.
                    if ids.iter().any(|arg| {
                        let ty = &p.node(*arg).ty;
                        matches!(ty, Type::Seq(_)) || ty.array_element().is_some()
                    }) && capabilities
                        .declared_scheme(*id)
                        .is_some_and(|scheme| declared_scalar_signature(scheme, ids.len()))
                    {
                        return Err(invalid(at, "missing HIR scalar lifting witness"));
                    }
                }
                if let Target::Constructor(id) = t {
                    kinds::variant(p, *id, Some(ids), &node.ty, at)?;
                }
                if let Target::NominalContext(role, method) = t {
                    let inputs: Vec<_> = ids.iter().map(|id| &p.node(*id).ty).collect();
                    nominal_functors::signature(
                        &capabilities,
                        *role,
                        *method,
                        &inputs,
                        &node.ty,
                        at,
                    )?;
                }
                if let Target::OrderedContext(op, owner) = t {
                    let inputs: Vec<_> = ids.iter().map(|id| &p.node(*id).ty).collect();
                    ordered_effects::signature(&capabilities, *op, owner, &inputs, &node.ty, at)?;
                }
                if let Target::Contextual(op, head) = t {
                    let inputs: Vec<_> = ids.iter().map(|id| &p.node(*id).ty).collect();
                    let class = if nominal_structures::signature(
                        &capabilities,
                        *op,
                        Some(*head),
                        &inputs,
                        &node.ty,
                        at,
                    )? {
                        crate::types::Class::TraversalEffect
                    } else {
                        abstract_contextual_signature(*op, *head, &inputs, &node.ty, at)?
                    };
                    capabilities.structure(*op, &inputs, &node.ty, at)?;
                    capabilities.require(
                        class,
                        &crate::types::Class::constructor_obligation(*head),
                        at,
                    )?;
                }
                if let Target::Builtin(op) = t {
                    let spec = builtins::for_operation(*op).expect("validated target");
                    if matches!(
                        op,
                        CoreOp::SequenceZipProduct | CoreOp::SequenceCartesianProduct
                    ) {
                        let accepted = checked_sequence_product_signature(
                            *op,
                            &[&p.node(ids[0]).ty],
                            &node.ty,
                        );
                        if !accepted {
                            return Err(invalid(
                                at,
                                "invalid HIR counted sequence product signature",
                            ));
                        }
                    }
                    if *op == CoreOp::ComprehensionEntries {
                        let accepted = checked_sequence_product_signature(
                            *op,
                            &[&p.node(ids[0]).ty],
                            &node.ty,
                        );
                        if !accepted {
                            return Err(invalid(
                                at,
                                "invalid HIR dictionary entry generator signature",
                            ));
                        }
                    }
                    if *op == CoreOp::ComprehensionRows {
                        let accepted = match (&p.node(ids[0]).ty, &node.ty) {
                            (Type::Never, Type::Never) => true,
                            (Type::Table(source) | Type::Seq(source), Type::Seq(row)) => {
                                operations::relational_same(source, row)
                            }
                            _ => false,
                        };
                        if !accepted {
                            return Err(invalid(at, "invalid HIR table comprehension source"));
                        }
                    }
                    if *op == CoreOp::TableRows {
                        let input = &p.node(ids[0]).ty;
                        let accepted = match (input, &node.ty) {
                            (Type::Never, Type::Never) => true,
                            (Type::Seq(source), Type::Table(row)) => {
                                operations::relational_same(source, row)
                            }
                            _ => false,
                        };
                        if !accepted {
                            return Err(invalid(at, "invalid HIR table row projection"));
                        }
                    }
                    if *op == CoreOp::ComprehensionDictionary {
                        let inputs = ids.iter().map(|id| &p.node(*id).ty).collect::<Vec<_>>();
                        if !(node.ty == Type::Never && inputs.contains(&&Type::Never)) {
                            let (
                                [Type::Fun(k_in, k_out), Type::Fun(v_in, v_out), Type::Seq(item)],
                                Type::Dict(key, value),
                            ) = (inputs.as_slice(), &node.ty)
                            else {
                                return Err(invalid(at, "invalid HIR dictionary comprehension"));
                            };
                            if !(operations::relational_same(k_in, item)
                                && operations::relational_same(v_in, item)
                                && operations::relational_same(k_out, key)
                                && operations::relational_same(v_out, value))
                            {
                                return Err(invalid(at, "invalid HIR dictionary projection types"));
                            }
                            capabilities.require(crate::types::Class::Hash, key, at)?;
                        }
                    }
                    if matches!(op, CoreOp::RenderScalar | CoreOp::RenderFormat) {
                        use crate::core::textus;
                        let input = &p.node(ids[0]).ty;
                        if !((input == &Type::Never && node.ty == Type::Never)
                            || (textus::scalar(input) && node.ty == Type::Prim(Prim::S)))
                        {
                            return Err(invalid(at, "invalid HIR scalar render signature"));
                        }
                        if *op == CoreOp::RenderFormat {
                            let settings = p.node(ids[1]);
                            let ExprKind::Literal(super::Literal::String(options)) = &settings.kind
                            else {
                                return Err(invalid(
                                    settings.span,
                                    "HIR text format options must be literal",
                                ));
                            };
                            let options = textus::parse_options(options)
                                .map_err(|reason| invalid(settings.span, reason))?;
                            if settings.ty != Type::Prim(Prim::S)
                                || (options.precision.is_some()
                                    && input != &Type::Never
                                    && !textus::supports_precision(input))
                            {
                                return Err(invalid(at, "invalid HIR text format options type"));
                            }
                        }
                    }
                    if capabilities::has_class_contract(*op) {
                        let inputs: Vec<_> = ids.iter().map(|id| &p.node(*id).ty).collect();
                        capabilities.operation(*op, &inputs, &node.ty, at)?;
                    }
                    let mathesis = spec.math_signature().is_some();
                    let algebra = spec.algebra_signature().is_some();
                    if *op == CoreOp::ToComplex {
                        operations::complex_conversion_signature(
                            &capabilities,
                            &p.node(ids[0]).ty,
                            &node.ty,
                            at,
                        )?;
                    }
                    if is_complex_arithmetic(*op) {
                        let [left, right] = ids.as_slice() else {
                            return Err(invalid(at, "invalid HIR binary arithmetic arity"));
                        };
                        let inputs = [&p.node(*left).ty, &p.node(*right).ty];
                        complex_arithmetic_signature(*op, inputs, &node.ty, at)?;
                        if *op == CoreOp::Add {
                            text_monoid_signature(*op, &inputs, &node.ty, at)?;
                        }
                    } else if let (CoreOp::Sum, [input]) = (op, ids.as_slice()) {
                        text_monoid_signature(*op, &[&p.node(*input).ty], &node.ty, at)?;
                    }
                    if *op == CoreOp::ArrayBindVector {
                        let [width, source] = ids.as_slice() else {
                            return Err(invalid(at, "invalid HIR dense binding arity"));
                        };
                        if !checked_dense_binding(p.node(*width), &p.node(*source).ty, &node.ty) {
                            return Err(invalid(
                                at,
                                "HIR dense binding disagrees with its checked signature",
                            ));
                        }
                    }
                    let structured = op.deferred_query()
                        || op.structured_io()
                        || matches!(op, CoreOp::ClockNow | CoreOp::ClockMonotonic);
                    let contextual = uses_contextual_signature(*op);
                    if op.lazy_stream()
                        || op.record_operation()
                        || is_new_dense_operation(*op)
                        || mathesis
                        || algebra
                        || structured
                        || contextual
                    {
                        let inputs: Vec<_> = ids.iter().map(|id| &p.arena[id.0].ty).collect();
                        if *op == CoreOp::Map {
                            nominal_functors::reject_native_fallback(p, &inputs, &node.ty, at)?;
                        }
                        if op.lazy_stream() {
                            streams::signature(*op, &inputs, &node.ty, at)?;
                        } else if op.record_operation() {
                            records::signature(p, *op, &inputs, &node.ty, Some(ids), at)?;
                        } else if mathesis {
                            mathesis_signature(spec, &inputs, &node.ty, at)?;
                        } else if algebra {
                            algebra_signature(spec, &inputs, &node.ty, at)?;
                        } else if contextual {
                            if !nominal_structures::signature(
                                &capabilities,
                                *op,
                                None,
                                &inputs,
                                &node.ty,
                                at,
                            )? {
                                contextual_signature(*op, &inputs, &node.ty, at)?;
                            }
                            capabilities.structure(*op, &inputs, &node.ty, at)?;
                        } else if structured {
                            structured_signature(p, *op, &inputs, &node.ty, at)?;
                        } else {
                            dense_signature(*op, &inputs, &node.ty, at)?;
                        }
                    }
                }
            }
            ExprKind::Tuple(ids) | ExprKind::Sequence(ids) => {
                for &id in ids {
                    child(id)?;
                }
            }
            ExprKind::Dictionary(entries) => {
                let (mut key_ty, mut value_ty) = match &node.ty {
                    Type::Dict(k, v) => (Some(k.as_ref()), Some(v.as_ref())),
                    Type::Never => (None, None),
                    _ => return Err(invalid(at, "invalid HIR dictionary result type")),
                };
                let mut bottom = false;
                for &(key, value) in entries {
                    for (id, target) in [(key, &mut key_ty), (value, &mut value_ty)] {
                        child(id)?;
                        let item = p.node(id);
                        if item.ty == Type::Never {
                            bottom = true;
                        } else if !operations::relational_same(
                            target.get_or_insert(&item.ty),
                            &item.ty,
                        ) {
                            return Err(invalid(
                                item.span,
                                "HIR dictionary entry disagrees with checked type",
                            ));
                        }
                    }
                }
                if (node.ty == Type::Never) != bottom {
                    return Err(invalid(at, "invalid HIR dictionary bottom evidence"));
                }
                if let Some(k) = key_ty {
                    capabilities.require(crate::types::Class::Hash, k, at)?;
                }
            }
            ExprKind::Record(fields) => {
                let mut names = HashMap::with_capacity(fields.len());
                for (name, id) in fields {
                    child(*id)?;
                    if names.insert(name.as_ref(), *id).is_some() {
                        return Err(invalid(at, "duplicate HIR record field"));
                    }
                }
                // Literal materialization must agree with the checked
                // layout consumed by projections, dictionaries, and tables.
                let layout = match &node.ty {
                    Type::Record(row) => Some((std::borrow::Cow::Borrowed(row), "structural row")),
                    Type::Never => None, // no record will be constructed
                    ty if ty.nominal_parts().is_some() => {
                        Some((
                            std::borrow::Cow::Owned(p.nominal_row(ty).ok_or_else(|| {
                                invalid(at, "invalid HIR nominal record instance")
                            })?),
                            "nominal schema",
                        ))
                    }
                    _ => {
                        return Err(invalid(
                            at,
                            "HIR record literal requires a checked record type",
                        ))
                    }
                };
                if let Some((layout, description)) = layout {
                    if layout.tail.is_some()
                        || layout.fields.len() != fields.len()
                        || !layout.fields.iter().all(|(label, expected)| {
                            names.get(label.as_str()).is_some_and(|id| {
                                let actual = &p.node(*id).ty;
                                *actual == Type::Never
                                    || operations::relational_same(expected, actual)
                            })
                        })
                    {
                        return Err(invalid(
                            at,
                            format!("HIR record fields disagree with checked {description}"),
                        ));
                    }
                }
            }
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                for &(condition, result) in branches {
                    child(condition)?;
                    child(result)?;
                }
                child(*otherwise)?;
            }
            ExprKind::Closure { formals, body } => {
                child(*body)?;
                for &id in formals {
                    introduce(&mut bindings, id, at)?;
                }
            }
            ExprKind::Pipeline(stages) => {
                if stages.is_empty() {
                    return Err(invalid(at, "empty HIR pipeline"));
                }
                for (j, stage) in stages.iter().enumerate() {
                    child(stage.expr)?;
                    match (j, stage.input) {
                        (0, None) => {}
                        (_, Some(id)) if j != 0 => introduce(&mut bindings, id, at)?,
                        _ => return Err(invalid(at, "invalid HIR pipeline input binding")),
                    }
                }
            }
            ExprKind::Fallible {
                boundary,
                steps,
                tail,
            } => {
                if !boundaries.insert(*boundary) {
                    return Err(invalid(at, "duplicate HIR error boundary"));
                }
                validate_steps(p, steps, *tail, i, at, &mut bindings, &mut callables)?;
            }
            ExprKind::Block { steps, tail, .. } => {
                validate_steps(p, steps, *tail, i, at, &mut bindings, &mut callables)?;
            }
            ExprKind::Raise { boundary, payload } => {
                child(*payload)?;
                escapes.push((*boundary, at));
            }
            ExprKind::Propagate { boundary, result } => {
                child(*result)?;
                escapes.push((*boundary, at));
            }
            ExprKind::Match { value, arms } => {
                child(*value)?;
                if arms.is_empty() {
                    return Err(invalid(at, "HIR match has no arms"));
                }
                for arm in arms {
                    child(arm.body)?;
                    let contains_sequence = pattern_binders(p, &arm.pattern, |id, span| {
                        introduce(&mut bindings, id, span)
                    })?;
                    if contains_sequence {
                        sequence_pattern_types(p, &arm.pattern, &p.node(*value).ty)?;
                    }
                }
            }
            ExprKind::Recover { result, arms } => {
                child(*result)?;
                for arm in arms {
                    child(arm.body)?;
                    match &arm.pattern {
                        Pattern::Wildcard => {}
                        Pattern::Bind(id) => introduce(&mut bindings, *id, arm.span)?,
                        Pattern::Constructor { id, fields } => {
                            let expected = constructor(p, *id, arm.span)?.payload.len();
                            if fields.len() != expected {
                                return Err(invalid(
                                    arm.span,
                                    "invalid HIR recovery pattern arity",
                                ));
                            }
                            for &binding in fields.iter().flatten() {
                                introduce(&mut bindings, binding, arm.span)?;
                            }
                        }
                    }
                }
            }
        }
    }
    if p.shape_contracts
        .keys()
        .any(|id| !callables.contains_key(id))
    {
        return Err(invalid(
            Span::default(),
            "HIR shape contract lacks a callable declaration",
        ));
    }
    for (id, at, usage) in references {
        if !bindings.contains(&id) {
            return Err(invalid(at, format!("unknown HIR symbol {}", id.0)));
        }
        let given = match usage {
            SymbolUse::Load => continue,
            SymbolUse::Reference => None,
            SymbolUse::Call(n) => Some(n),
        };
        let expected = callables
            .get(&id)
            .ok_or_else(|| invalid(at, "HIR callable target refers to a value binding"))?;
        if given.is_some_and(|n| n != *expected) {
            return Err(invalid(
                at,
                format!("HIR callable target expects {expected} operand(s)"),
            ));
        }
    }
    for (id, at) in escapes {
        if !boundaries.contains(&id) {
            return Err(invalid(at, format!("unknown HIR error boundary {}", id.0)));
        }
    }
    let lexical_slots = validate_lexical_ownership(p, &capabilities)?;
    super::effect_requirements::validate_contracts(p)?;
    *p.lexical_slots.borrow_mut() = Some(lexical_slots);
    p.record_callable_descriptors(capabilities.definitions().values().copied());
    p.derive_record_slots();
    Ok(())
}

/// Lowering owns a contiguous, post-order tree, not a shared expression DAG.
/// This gives an exact scope test without walking ancestor chains per load.
fn validate_steps(
    p: &HirProgram,
    steps: &[Step],
    tail: Option<ExprId>,
    limit: usize,
    span: Span,
    bindings: &mut HashSet<SymbolId>,
    callables: &mut HashMap<SymbolId, usize>,
) -> Result<(), Error> {
    for step in steps {
        match step {
            Step::Define(def) => definition(p, def, limit, bindings, callables)?,
            Step::Evaluate { binding, body } => {
                edge(*body, limit, span)?;
                if let Some(id) = binding {
                    introduce(bindings, *id, span)?;
                }
            }
        }
    }
    if let Some(tail) = tail {
        edge(tail, limit, span)?;
    }
    Ok(())
}

/// Counted products and dictionary iteration construct tuples with a
/// statically known field at each position.
pub(super) fn checked_sequence_product_signature(
    op: CoreOp,
    inputs: &[&Type],
    output: &Type,
) -> bool {
    use operations::relational_same;
    match (op, inputs, output) {
        (
            CoreOp::SequenceZipProduct
            | CoreOp::SequenceCartesianProduct
            | CoreOp::ComprehensionEntries,
            [Type::Never],
            Type::Never,
        ) => true,
        (
            CoreOp::SequenceZipProduct | CoreOp::SequenceCartesianProduct,
            [Type::Tuple(sources)],
            Type::Seq(item),
        ) => {
            let Type::Tuple(fields) = item.as_ref() else {
                return false;
            };
            crate::core::comprehensio::PRODUCT_WIDTH.contains(&sources.len())
                && sources.len() == fields.len()
                && sources.iter().zip(fields).all(|(source, field)| {
                    matches!(source, Type::Seq(input) if relational_same(input, field))
                })
        }
        (CoreOp::ComprehensionEntries, [Type::Seq(source)], Type::Seq(output))
        | (CoreOp::ComprehensionEntries, [Type::Table(source)], Type::Table(output)) => {
            relational_same(source, output)
        }
        (CoreOp::ComprehensionEntries, [Type::Dict(key, value)], Type::Seq(item)) => {
            matches!(item.as_ref(), Type::Tuple(fields) if matches!(
                fields.as_slice(), [k, v] if relational_same(key, k) && relational_same(value, v)
            ))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
