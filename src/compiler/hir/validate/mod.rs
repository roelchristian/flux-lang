//! Structural admission checks for stand-alone typed HIR.
mod capabilities;
mod lexical;
mod nominal_functors;
mod operations;
mod records;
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
use lexical::validate_lexical_ownership;
use operations::{
    abstract_contextual_signature, algebra_signature, complex_arithmetic_signature,
    contextual_signature, dense_signature, is_complex_arithmetic, is_new_dense_operation,
    layout_matches, mathesis_signature, relational_same, structured_signature,
    text_monoid_signature, uses_contextual_signature,
};
use std::collections::{HashMap, HashSet};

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
            if let Type::ApplyCtor(id, _) = node {
                heads.insert(*id);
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
    if let Some(inputs) = p.shape_inputs(def.symbol) {
        let bad = || invalid(def.span, "invalid HIR array shape input contract");
        if inputs.len() != def.formals.len() || inputs.iter().all(Option::is_none) {
            return Err(bad());
        }
        let mut ty = &def.scheme.ty;
        for input in inputs.iter() {
            let Type::Fun(arg, rest) = ty else {
                return Err(bad());
            };
            if input
                .as_ref()
                .is_some_and(|input| !valid_shape_input(input, arg, 0))
            {
                return Err(bad());
            }
            ty = rest;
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

fn valid_shape_input(input: &crate::core::shape::Refinement, ty: &Type, depth: usize) -> bool {
    use crate::core::shape::{Dimension, Refinement, MAX_RANK, MAX_VARIABLES, MAX_WRAPPER_DEPTH};

    if depth > MAX_WRAPPER_DEPTH {
        return false;
    }
    match (input, ty) {
        (Refinement::Array(dims), ty) => {
            ty.array_element().is_some()
                && dims.len() <= MAX_RANK
                && dims
                    .iter()
                    .all(|d| !matches!(d, Dimension::Slot(i) if *i >= MAX_VARIABLES))
        }
        (Refinement::Optional(inner), Type::Optional(ty)) => {
            valid_shape_input(inner, ty, depth + 1)
        }
        (Refinement::Result { success, failure }, Type::Result(ok, err)) => {
            (success.is_some() || failure.is_some())
                && success
                    .as_deref()
                    .is_none_or(|shape| valid_shape_input(shape, ok, depth + 1))
                && failure
                    .as_deref()
                    .is_none_or(|shape| valid_shape_input(shape, err, depth + 1))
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
        Target::Contextual(op, _) => {
            crate::core::operation::ContextForm::evidence_form(*op)
                .ok_or_else(|| invalid(span, "invalid HIR contextual witness operation"))?;
            builtins::for_operation(*op)
                .ok_or_else(|| invalid(span, "unregistered HIR contextual witness operation"))?
                .arity
        }
        Target::Projection(_) => 1,
        Target::NominalMap(_) => 2,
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

/// Validate the arena and witnesses before executing external or newly lowered
/// HIR. This checks structural integrity, not source typing or effect inference.
pub fn validate(p: &HirProgram) -> Result<(), Error> {
    // Public raw HIR may have been edited since its last successful check.
    *p.root_captures.borrow_mut() = None;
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
    let mut references = Vec::new();
    let mut source_ids = HashSet::new();
    let mut boundaries = HashSet::new();
    let mut escapes = Vec::new();
    for (i, node) in p.arena.iter().enumerate() {
        let at = node.span;
        capabilities.visit(i, node)?;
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
        match &node.kind {
            ExprKind::Literal(_) => {}
            ExprKind::Load(id) => references.push((*id, at, SymbolUse::Load)),
            ExprKind::Reference(t) => {
                target(p, t, None, at, &mut references)?;
                if let Target::NominalMap(method) = t {
                    nominal_functors::reference(p, *method, &node.ty, at)?;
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
                    let class = abstract_contextual_signature(*op, *head, &inputs, output, at)?;
                    capabilities.structure(*op, &inputs, output, at)?;
                    capabilities.require(
                        class,
                        &crate::types::Class::constructor_obligation(*head),
                        at,
                    )?;
                }
                if let Target::Builtin(op) = t {
                    let spec = builtins::for_operation(*op).expect("validated target");
                    if capabilities::has_class_contract(*op) {
                        capabilities.reference(*op, spec.arity, &node.ty, at)?;
                    }
                    let mathesis = spec.math_signature().is_some();
                    let algebra = spec.algebra_signature().is_some();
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
                    let structured = op.deferred_query() || op.structured_io();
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
                            complex_arithmetic_signature([inputs[0], inputs[1]], output, at)?;
                        } else if text_monoid {
                            text_monoid_signature(*op, &inputs, output, at)?;
                        } else if contextual {
                            contextual_signature(*op, &inputs, output, at)?;
                            capabilities.structure(*op, &inputs, output, at)?;
                        } else if structured {
                            structured_signature(*op, &inputs, output, at)?;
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
                if let Target::NominalMap(method) = t {
                    let [callback, input] = ids.as_slice() else {
                        return Err(invalid(at, "invalid nominal map arity"));
                    };
                    nominal_functors::signature(
                        p,
                        *method,
                        &p.node(*callback).ty,
                        &p.node(*input).ty,
                        &node.ty,
                        at,
                    )?;
                }
                if let Target::Contextual(op, head) = t {
                    let inputs: Vec<_> = ids.iter().map(|id| &p.node(*id).ty).collect();
                    let class = abstract_contextual_signature(*op, *head, &inputs, &node.ty, at)?;
                    capabilities.structure(*op, &inputs, &node.ty, at)?;
                    capabilities.require(
                        class,
                        &crate::types::Class::constructor_obligation(*head),
                        at,
                    )?;
                }
                if let Target::Builtin(op) = t {
                    let spec = builtins::for_operation(*op).expect("validated target");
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
                    if is_complex_arithmetic(*op) {
                        let [left, right] = ids.as_slice() else {
                            return Err(invalid(at, "invalid HIR binary arithmetic arity"));
                        };
                        let inputs = [&p.node(*left).ty, &p.node(*right).ty];
                        complex_arithmetic_signature(inputs, &node.ty, at)?;
                        if *op == CoreOp::Add {
                            text_monoid_signature(*op, &inputs, &node.ty, at)?;
                        }
                    } else if let (CoreOp::Sum, [input]) = (op, ids.as_slice()) {
                        text_monoid_signature(*op, &[&p.node(*input).ty], &node.ty, at)?;
                    }
                    let structured = op.deferred_query() || op.structured_io();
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
                            contextual_signature(*op, &inputs, &node.ty, at)?;
                            capabilities.structure(*op, &inputs, &node.ty, at)?;
                        } else if structured {
                            structured_signature(*op, &inputs, &node.ty, at)?;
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
    if p.shape_inputs.keys().any(|id| !callables.contains_key(id)) {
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
    validate_lexical_ownership(p, &capabilities)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{lower, LiftMode};

    fn checked_hir(source: &str) -> HirProgram {
        let program = crate::parser::parse(source).unwrap();
        let names = crate::resolve::resolve(&program).unwrap();
        let types = crate::infer::infer(&program, &names).unwrap();
        lower(&program, &types, &names).unwrap()
    }

    #[test]
    fn shaped_input_admission_checks_each_result_branch_against_its_own_type() {
        use crate::core::shape::{Dimension, Refinement};

        let mut ir = checked_hir("echo(x: ?(array[z | 2] ^ s)): ?(array[z] ^ s) := x");
        validate(&ir).unwrap();
        let &id = ir.shape_inputs.keys().next().unwrap();
        let array = Box::new(Refinement::Array(Box::new([Dimension::Exact(2)])));
        ir.shape_inputs.insert(
            id,
            [Some(Refinement::Optional(Box::new(Refinement::Result {
                success: None,
                failure: Some(array),
            })))]
            .into(),
        );
        assert!(validate(&ir)
            .unwrap_err()
            .message
            .contains("invalid HIR array shape input contract"));
    }

    #[test]
    fn dense_pointwise_plans_are_checked_before_execution() {
        let ir =
            checked_hir("a := form [1n] [1z]; b := + a a; c := + a 1z; d := + 1z a; e := -: a;");
        validate(&ir).unwrap();
        let modes = ir
            .groups
            .iter()
            .flatten()
            .filter_map(|d| ir.node(d.body).lift_mode)
            .collect::<Vec<_>>();
        assert_eq!(
            modes,
            [
                LiftMode::ArrayPair,
                LiftMode::LeftArray,
                LiftMode::RightArray,
                LiftMode::LeftArray
            ]
        );
        let mut forged = ir.clone();
        let i = forged
            .arena
            .iter()
            .position(|node| node.lift_mode == Some(LiftMode::ArrayPair))
            .unwrap();
        forged.arena[i].lift_mode = Some(LiftMode::Pairwise);
        assert!(validate(&forged)
            .unwrap_err()
            .message
            .contains("lifting evidence"));
        forged.arena[i].lift_mode = Some(LiftMode::ArrayPair);
        forged.arena[i].ty = Type::Prim(Prim::Z);
        assert!(validate(&forged)
            .unwrap_err()
            .message
            .contains("result shape"));
    }

    #[test]
    fn a_forged_array_callable_signature_is_not_admitted() {
        let mut ir = checked_hir("f:[n]->[z]->array[z] := &form; g:array[z]->[n] := &dim;");
        validate(&ir).unwrap();
        let node = ir
            .arena
            .iter_mut()
            .find(|node| {
                matches!(
                    node.kind,
                    ExprKind::Reference(Target::Builtin(CoreOp::ArrayForm))
                )
            })
            .unwrap();
        node.ty = Type::Fun(Box::new(Type::Prim(Prim::N)), Box::new(Type::Prim(Prim::Z)));
        assert!(validate(&ir)
            .unwrap_err()
            .message
            .contains("incomplete HIR dense-array callable type"));
    }
    #[test]
    fn symbolic_action_map_is_lowered_and_admitted_by_its_static_context() {
        let ir = checked_hir(
            r#"<< "act";
                inc(x:z):z := + x 1z;
                mapped:!z := @: &inc (act.pure 2z);
                mapper:(z->z)->!z->!z := &@:;"#,
        );
        validate(&ir).unwrap();
        for reference in [false, true] {
            let mut forged = ir.clone();
            let target = forged
                .arena
                .iter_mut()
                .find_map(|node| match &mut node.kind {
                    ExprKind::Reference(t @ Target::Builtin(CoreOp::ActionMap)) if reference => {
                        Some(t)
                    }
                    ExprKind::Call(t @ Target::Builtin(CoreOp::ActionMap), _) if !reference => {
                        Some(t)
                    }
                    _ => None,
                })
                .expect("action map operation must be statically selected");
            *target = Target::Builtin(CoreOp::Map);
            assert!(validate(&forged)
                .unwrap_err()
                .message
                .contains("HIR contextual operation"));
        }
    }

    #[test]
    fn contextual_unit_lowers_to_concrete_checked_calls_and_references() {
        let ir = checked_hir(
            "a:?z := @1 3z; b:z^s := @1 4z; c:!z := @1 5z; d:[z] := @1 6z; unit:z->[z] := &@1;",
        );
        validate(&ir).unwrap();
        for expected in [
            CoreOp::Present,
            CoreOp::ResultSuccess,
            CoreOp::ActionPure,
            CoreOp::SequencePure,
        ] {
            assert!(ir.arena.iter().any(|node| matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(op), _) if op == expected
            )));
        }

        let mut forged = ir.clone();
        let reference = forged
            .arena
            .iter_mut()
            .find(|node| {
                matches!(
                    node.kind,
                    ExprKind::Reference(Target::Builtin(CoreOp::SequencePure))
                )
            })
            .expect("first-class contextual unit selects a concrete sequence operation");
        reference.ty = Type::Fun(Box::new(Type::Prim(Prim::Z)), Box::new(Type::Prim(Prim::S)));
        assert!(validate(&forged)
            .unwrap_err()
            .message
            .contains("HIR contextual operation"));

        let mut forged = ir;
        let target = forged
            .arena
            .iter_mut()
            .find_map(|node| match &mut node.kind {
                ExprKind::Call(target @ Target::Builtin(CoreOp::SequencePure), _) => Some(target),
                _ => None,
            })
            .unwrap();
        *target = Target::Builtin(CoreOp::ContextPure);
        assert!(validate(&forged)
            .unwrap_err()
            .message
            .contains("concrete identity"));
    }

    #[test]
    fn operatoria_admission_rejects_unresolved_aliases_and_wrong_endomorphisms() {
        let ir = checked_hir(
            "step(x:z):z := + x 1z; modify := @>^ 3n &step; applied := @:: (?1 &step) (?1 7z);",
        );
        validate(&ir).unwrap();
        let mut forged = ir.clone();
        let apply = forged
            .arena
            .iter_mut()
            .find_map(|node| match &mut node.kind {
                ExprKind::Call(target @ Target::Builtin(CoreOp::OptAp), _) => Some(target),
                _ => None,
            })
            .expect("contextual application must select optional apply");
        *apply = Target::Builtin(CoreOp::ContextApply);
        assert!(validate(&forged)
            .unwrap_err()
            .message
            .contains("concrete identity"));

        let mut forged = ir;
        let iteration = forged
            .arena
            .iter_mut()
            .find(|n| matches!(n.kind, ExprKind::Call(Target::Builtin(CoreOp::Iterate), _)))
            .expect("modifier must contain a checked iteration");
        iteration.ty = Type::Prim(Prim::S);
        assert!(validate(&forged)
            .unwrap_err()
            .message
            .contains("checked signature"));
    }

    #[test]
    fn forged_contextus_callback_payloads_and_error_arms_are_rejected() {
        let ir = checked_hir(
            r#"<< "act"; << "res";
                inc(x:z):z := + x 1z;
                ready_fn:(z->z)^s := ^1 &inc;
                ready_arg:z^s := ^1 4z;
                applied:z^s := res.ap ready_fn ready_arg;
                apply:((z->z)^s)->(z^s)->(z^s) := &res.ap;
                bind:(z->!z)->!z->!z := &act.bind;"#,
        );
        validate(&ir).unwrap();
        for (op, reference) in [
            (CoreOp::ResAp, false),
            (CoreOp::ResAp, true),
            (CoreOp::ActionBind, true),
        ] {
            let mut forged = ir.clone();
            let node = forged
                .arena
                .iter_mut()
                .find(|node| match node.kind {
                    ExprKind::Call(Target::Builtin(target), _) => !reference && target == op,
                    ExprKind::Reference(Target::Builtin(target)) => reference && target == op,
                    _ => false,
                })
                .unwrap();
            let mut ty = &mut node.ty;
            if reference {
                for _ in 0..2 {
                    let Type::Fun(_, next) = ty else {
                        panic!("expected fully checked callable type")
                    };
                    ty = next;
                }
            }
            match ty {
                Type::Result(_, err) | Type::Action(err) => **err = Type::Prim(Prim::R),
                _ => panic!("expected contextual output type"),
            }
            assert!(validate(&forged)
                .unwrap_err()
                .message
                .contains("HIR contextual operation"));
        }
    }

    #[test]
    fn optional_choice_rejects_forged_callback_evidence() {
        let ir = checked_hir(
            r#"<< "opt";
                fallback(u:()):?z := ?1 9z;
                result := opt.or_else &fallback (?1 7z);
                reference:(()->?z)->?z->?z := &opt.or_else;"#,
        );
        validate(&ir).unwrap();
        for reference in [false, true] {
            let mut forged = ir.clone();
            let node = forged
                .arena
                .iter_mut()
                .find(|node| match node.kind {
                    ExprKind::Call(Target::Builtin(CoreOp::OptOrElse), _) => !reference,
                    ExprKind::Reference(Target::Builtin(CoreOp::OptOrElse)) => reference,
                    _ => false,
                })
                .unwrap();
            let mut output = &mut node.ty;
            if reference {
                for _ in 0..2 {
                    let Type::Fun(_, rest) = output else {
                        panic!("expected fully checked optional-or-else signature")
                    };
                    output = rest;
                }
            }
            let Type::Optional(item) = output else {
                panic!("expected optional result")
            };
            **item = Type::Prim(Prim::S);
            assert!(validate(&forged)
                .unwrap_err()
                .message
                .contains("HIR contextual operation"));
        }
    }

    #[test]
    fn derived_contextual_operations_reject_forged_return_payloads() {
        let ir = checked_hir(
            r#"
<< "res" : result
<< "act"
both(a:z, b:z):z := + a b
item : z^s := ^1 3z
lifted : z^s := result.lift2 &both item item
nested : !(!z) := act.pure (act.pure 1z)
joined : !z := act.join nested
lift : (z->z->z) -> (z^s) -> (z^s) -> (z^s) := &result.lift2
join : !(!z) -> !z := &act.join
"#,
        );
        validate(&ir).unwrap();
        for (op, reference, arity) in [
            (CoreOp::ResLift2, false, 3),
            (CoreOp::ResLift2, true, 3),
            (CoreOp::ActionJoin, false, 1),
            (CoreOp::ActionJoin, true, 1),
        ] {
            let mut forged = ir.clone();
            let node = forged
                .arena
                .iter_mut()
                .find(|node| match node.kind {
                    ExprKind::Call(Target::Builtin(target), _) => !reference && target == op,
                    ExprKind::Reference(Target::Builtin(target)) => reference && target == op,
                    _ => false,
                })
                .unwrap();
            let mut ty = &mut node.ty;
            if reference {
                for _ in 0..arity {
                    let Type::Fun(_, next) = ty else {
                        panic!("expected fully checked callable type")
                    };
                    ty = next;
                }
            }
            match ty {
                Type::Result(ok, _) | Type::Action(ok) => **ok = Type::Prim(Prim::R),
                _ => panic!("expected contextual output type"),
            }
            assert!(validate(&forged)
                .unwrap_err()
                .message
                .contains("HIR contextual operation"));
        }
    }

    #[test]
    fn fallible_action_signatures_validate_directly_and_as_references() {
        let ir = checked_hir(
            r#"
<< "act"
render(x:z):s := "mapped"
next(x:z):!(s^s) := act.pure (^1 "next")
source:!(z^s) := act.pure (^1 7z)
mapped:!(s^s) := act.map_result &render source
bound:!(s^s) := act.bind_result &next source
traversed:!([s]^s) := act.traverse_result &next [7z]
map:(z->s)->!(z^s)->!(s^s) := &act.map_result
bind:(z->!(s^s))->!(z^s)->!(s^s) := &act.bind_result
traverse:(z->!(s^s))->[z]->!([s]^s) := &act.traverse_result
"#,
        );
        validate(&ir).unwrap();

        for (op, reference) in [
            (CoreOp::ActionMapResult, false),
            (CoreOp::ActionMapResult, true),
            (CoreOp::ActionBindResult, false),
            (CoreOp::ActionBindResult, true),
            (CoreOp::ActionTraverseResult, false),
            (CoreOp::ActionTraverseResult, true),
        ] {
            for forge_error in [false, true] {
                let mut forged = ir.clone();
                let node = forged
                    .arena
                    .iter_mut()
                    .find(|node| match node.kind {
                        ExprKind::Call(Target::Builtin(target), _) => !reference && target == op,
                        ExprKind::Reference(Target::Builtin(target)) => reference && target == op,
                        _ => false,
                    })
                    .unwrap();
                let mut ty = &mut node.ty;
                if reference {
                    for _ in 0..2 {
                        let Type::Fun(_, next) = ty else {
                            panic!("expected fully checked callable type");
                        };
                        ty = next;
                    }
                }
                let Type::Action(inner) = ty else {
                    panic!("expected action output");
                };
                let Type::Result(payload, error) = inner.as_mut() else {
                    panic!("expected result payload");
                };
                if forge_error {
                    **error = Type::Prim(Prim::R);
                } else {
                    **payload = Type::Prim(Prim::Z);
                }
                assert!(validate(&forged)
                    .unwrap_err()
                    .message
                    .contains("HIR contextual operation"));
            }
        }
    }

    #[test]
    fn nominal_action_conversion_and_forcing_require_independent_evidence() {
        let ir = checked_hir(
            r#"
<< "actopt"
<< "act"
raw : !(?z) := act.pure (?1 1z)
wrapped := actopt.wrap raw
!^ =>
    ! print (! actopt.unwrap wrapped)
"#,
        );
        validate(&ir).unwrap();

        let mut confuse_conversion = ir.clone();
        let wrap = confuse_conversion
            .arena
            .iter_mut()
            .find(|node| {
                matches!(
                    node.kind,
                    ExprKind::Call(Target::Builtin(CoreOp::ActOptWrap), _)
                )
            })
            .unwrap();
        let ExprKind::Call(target, _) = &mut wrap.kind else {
            unreachable!()
        };
        *target = Target::Builtin(CoreOp::ActOptUnwrap);
        assert!(validate(&confuse_conversion)
            .unwrap_err()
            .message
            .contains("HIR contextual operation"));

        let mut force_wrapper = ir.clone();
        let direct_force = force_wrapper
            .arena
            .iter_mut()
            .find(|node| {
                node.ty == Type::Optional(Box::new(Type::Prim(Prim::Z)))
                    && matches!(
                        node.kind,
                        ExprKind::Call(Target::Builtin(CoreOp::Execute), _)
                    )
            })
            .unwrap();
        let ExprKind::Call(_, args) = &direct_force.kind else {
            unreachable!()
        };
        let unwrap_id = args[0];
        force_wrapper.arena[unwrap_id.0].ty = Type::actopt(Type::Prim(Prim::Z));
        assert!(validate(&force_wrapper)
            .unwrap_err()
            .message
            .contains("HIR contextual operation"));
    }
    #[test]
    fn composed_action_signatures_reject_forged_direct_and_first_class_outputs() {
        let ir = checked_hir(
            r#"
<< "act" : effects
render(x:z):s := "rendered"
next(x:z):!(?s) := effects.pure (?1 "next")
optional:!(?z) := effects.pure (?1 7z)
function:!(?(z->s)) := effects.pure (?1 &render)
result:!(z^s) := effects.pure (^1 7z)
result_function:!((z->s)^s) := effects.pure (^1 &render)

mapped := effects.map_optional &render optional
bound := effects.bind_optional &next optional
applied := effects.ap_optional function optional
traversed := effects.traverse_optional &next [7z]
collected := effects.collect_optional [optional]
result_applied := effects.ap_result result_function result
result_collected := effects.collect_result [result]

map:(z->s)->!(?z)->!(?s) := &effects.map_optional
bind:(z->!(?s))->!(?z)->!(?s) := &effects.bind_optional
apply:!(?(z->s))->!(?z)->!(?s) := &effects.ap_optional
traverse:(z->!(?s))->[z]->!(?[s]) := &effects.traverse_optional
collect:[!(?z)]->!(?[z]) := &effects.collect_optional
apply_result:!((z->s)^s)->!(z^s)->!(s^s) := &effects.ap_result
collect_result:[!(z^s)]->!([z]^s) := &effects.collect_result
"#,
        );
        validate(&ir).unwrap();

        for (op, arity) in [
            (CoreOp::ActionMapOptional, 2),
            (CoreOp::ActionBindOptional, 2),
            (CoreOp::ActionApOptional, 2),
            (CoreOp::ActionTraverseOptional, 2),
            (CoreOp::ActionCollectOptional, 1),
            (CoreOp::ActionApResult, 2),
            (CoreOp::ActionCollectResult, 1),
        ] {
            for reference in [false, true] {
                let mut forged = ir.clone();
                let node = forged
                    .arena
                    .iter_mut()
                    .find(|node| match node.kind {
                        ExprKind::Call(Target::Builtin(target), _) => !reference && target == op,
                        ExprKind::Reference(Target::Builtin(target)) => reference && target == op,
                        _ => false,
                    })
                    .unwrap();
                let mut ty = &mut node.ty;
                if reference {
                    for _ in 0..arity {
                        let Type::Fun(_, next) = ty else {
                            panic!("expected fully checked callable type")
                        };
                        ty = next;
                    }
                }
                let Type::Action(inner) = ty else {
                    panic!("expected action output");
                };
                match inner.as_mut() {
                    Type::Optional(item) => **item = Type::Prim(Prim::R),
                    Type::Result(_, error) => **error = Type::Prim(Prim::R),
                    _ => panic!("expected composed action"),
                }
                assert!(validate(&forged)
                    .unwrap_err()
                    .message
                    .contains("HIR contextual operation"));
            }
        }
    }

    #[test]
    fn sequence_product_signatures_reject_forged_output_shapes_or_payloads() {
        let ir = checked_hir(
            r#"
<< "seq" : alternatives
choose(x:z):[s] := ["x"]
collected := alternatives.collect [[1z] [2z]]
traversed := @>/ &choose [1z 2z]
collect : [[z]] -> [[z]] := &alternatives.collect
traverse : (z -> [s]) -> [z] -> [[s]] := &alternatives.traverse
"#,
        );
        validate(&ir).unwrap();
        for (op, arity) in [(CoreOp::SeqCollect, 1), (CoreOp::SeqTraverse, 2)] {
            for reference in [false, true] {
                for forged_output in [
                    Type::Seq(Box::new(Type::Prim(Prim::Z))),
                    Type::Seq(Box::new(Type::Seq(Box::new(Type::Prim(Prim::R))))),
                ] {
                    let mut forged = ir.clone();
                    let node = forged
                        .arena
                        .iter_mut()
                        .find(|node| match node.kind {
                            ExprKind::Call(Target::Builtin(target), _) => {
                                !reference && target == op
                            }
                            ExprKind::Reference(Target::Builtin(target)) => {
                                reference && target == op
                            }
                            _ => false,
                        })
                        .unwrap();
                    let mut ty = &mut node.ty;
                    if reference {
                        for _ in 0..arity {
                            let Type::Fun(_, next) = ty else {
                                panic!("expected checked callable");
                            };
                            ty = next;
                        }
                    }
                    *ty = forged_output;
                    assert!(validate(&forged)
                        .unwrap_err()
                        .message
                        .contains("HIR contextual operation"));
                }
            }
        }
    }

    #[test]
    fn traversal_shape_and_result_error_layers_are_independently_admitted() {
        let ir = checked_hir(
            r#"
<< "res"
callback(x:z):q^z := ^1 1q
source:z^s := ^1 3z
direct := @>/ &callback source
reference : (z -> q^z) -> (z^s) -> (q^s)^z := &res.traverse
"#,
        );
        validate(&ir).unwrap();
        for reference in [false, true] {
            for forged in [
                Type::Result(
                    Box::new(Type::Optional(Box::new(Type::Prim(Prim::Q)))),
                    Box::new(Type::Prim(Prim::Z)),
                ),
                Type::Result(
                    Box::new(Type::Result(
                        Box::new(Type::Prim(Prim::Q)),
                        Box::new(Type::Prim(Prim::Z)),
                    )),
                    Box::new(Type::Prim(Prim::Z)),
                ),
                Type::Result(
                    Box::new(Type::Result(
                        Box::new(Type::Prim(Prim::Q)),
                        Box::new(Type::Prim(Prim::S)),
                    )),
                    Box::new(Type::Prim(Prim::S)),
                ),
            ] {
                let mut modified = ir.clone();
                let node = modified
                    .arena
                    .iter_mut()
                    .find(|node| match node.kind {
                        ExprKind::Call(Target::Builtin(CoreOp::ResTraverse), _) => !reference,
                        ExprKind::Reference(Target::Builtin(CoreOp::ResTraverse)) => reference,
                        _ => false,
                    })
                    .unwrap();
                let mut ty = &mut node.ty;
                if reference {
                    for _ in 0..2 {
                        let Type::Fun(_, next) = ty else {
                            panic!("expected checked callable");
                        };
                        ty = next;
                    }
                }
                *ty = forged;
                assert!(validate(&modified)
                    .unwrap_err()
                    .message
                    .contains("HIR contextual operation"));
            }
        }
    }

    #[test]
    fn selected_fold_rejects_forged_accumulator_type() {
        let ir = checked_hir(
            r#"
chosen : ?z := ?1 3z
direct := /: &+ 1z chosen
reference : (z -> z -> z) -> z -> ?z -> z := &/:
"#,
        );
        validate(&ir).unwrap();
        for reference in [false, true] {
            let mut modified = ir.clone();
            let node = modified
                .arena
                .iter_mut()
                .find(|node| match node.kind {
                    ExprKind::Call(Target::Builtin(CoreOp::Fold), _) => !reference,
                    ExprKind::Reference(Target::Builtin(CoreOp::Fold)) => reference,
                    _ => false,
                })
                .unwrap();
            let mut ty = &mut node.ty;
            if reference {
                for _ in 0..3 {
                    let Type::Fun(_, next) = ty else {
                        panic!("expected fold callable");
                    };
                    ty = next;
                }
            }
            *ty = Type::Prim(Prim::S);
            assert!(validate(&modified)
                .unwrap_err()
                .message
                .contains("HIR contextual operation"));
        }
    }

    #[test]
    fn forged_tensor_outputs_cannot_fool_direct_or_reference_admission() {
        let ir = checked_hir(
            r#"<< "arr";
                a:array[z] := form [1] [2z];
                b:array[d] := form [1] [2.50d];
                selected:?array[z] := arr.gather 1 [1] a;
                gather:n->[n]->array[z]->?array[z] := &arr.gather;
                contracted:array[d] := arr.contract [1] [1] a b;
                contract:[n]->[n]->array[z]->array[d]->array[d] := &arr.contract;"#,
        );
        validate(&ir).unwrap();
        for (target, reference, forged_output) in [
            (
                CoreOp::ArrayGather,
                false,
                Type::dense_array(Type::Prim(Prim::Z)),
            ),
            (
                CoreOp::ArrayGather,
                true,
                Type::Optional(Box::new(Type::dense_array(Type::Prim(Prim::R)))),
            ),
            (
                CoreOp::ArrayContract,
                false,
                Type::dense_array(Type::Prim(Prim::R)),
            ),
            (
                CoreOp::ArrayContract,
                true,
                Type::dense_array(Type::Prim(Prim::Z)),
            ),
        ] {
            let mut forged = ir.clone();
            let node = forged
                .arena
                .iter_mut()
                .find(|node| match node.kind {
                    ExprKind::Reference(Target::Builtin(op)) => reference && op == target,
                    ExprKind::Call(Target::Builtin(op), _) => !reference && op == target,
                    _ => false,
                })
                .unwrap();
            let mut ty = &mut node.ty;
            if reference {
                let arity = builtins::for_operation(target).unwrap().arity;
                for _ in 0..arity {
                    let Type::Fun(_, next) = ty else {
                        panic!("expected callable type");
                    };
                    ty = next;
                }
            }
            *ty = forged_output;
            let diagnostic = validate(&forged).unwrap_err();
            assert!(
                diagnostic.message.contains("HIR tensor operation"),
                "{diagnostic}"
            );
        }
    }

    #[test]
    fn tensor_admission_links_callback_inputs_to_array_element_types() {
        let ir = checked_hir(
            r#"<< "arr";
                an:array[n] := form [1] [1n];
                az:array[z] := form [1] [2z];
                convert(x:array[n], y:array[z]):s := "cell";
                cells:array[s] := arr.rank2 [0 0] &convert an az;
                rank:[n]->(array[n]->array[z]->s)->array[n]->array[z]->array[s] := &arr.rank2;"#,
        );
        validate(&ir).unwrap();
        for reference in [false, true] {
            let mut forged = ir.clone();
            let callback = if reference {
                let node = forged
                    .arena
                    .iter_mut()
                    .find(|node| {
                        matches!(
                            node.kind,
                            ExprKind::Reference(Target::Builtin(CoreOp::ArrayRankPair))
                        )
                    })
                    .unwrap();
                let Type::Fun(_, args) = &mut node.ty else {
                    panic!("expected checked ranks");
                };
                let Type::Fun(callback, _) = args.as_mut() else {
                    panic!("expected checked callback");
                };
                callback.as_mut()
            } else {
                let callback = forged
                    .arena
                    .iter()
                    .find_map(|node| match &node.kind {
                        ExprKind::Call(Target::Builtin(CoreOp::ArrayRankPair), args) => {
                            Some(args[1])
                        }
                        _ => None,
                    })
                    .unwrap();
                &mut forged.arena[callback.0].ty
            };
            let Type::Fun(_, rest) = callback else {
                panic!("expected curried callback");
            };
            let Type::Fun(right, _) = rest.as_mut() else {
                panic!("expected second callback input");
            };
            **right = Type::dense_array(Type::Prim(Prim::R));
            let diagnostic = validate(&forged).unwrap_err();
            assert!(
                diagnostic.message.contains("HIR tensor operation"),
                "{diagnostic}"
            );
        }
    }

    #[test]
    fn forged_algebra_result_and_reference_domains_are_rejected() {
        let ir = checked_hir(
            r#"<<"lin"; m:array[n] := form [1 1] [2];
                det:z^linerr := lin.det m; f:array[n]->z^linerr := &lin.det;"#,
        );
        validate(&ir).unwrap();
        for reference in [false, true] {
            let mut forged = ir.clone();
            let node = forged
                .arena
                .iter_mut()
                .find(|node| match node.kind {
                    ExprKind::Reference(Target::Builtin(CoreOp::LinDet)) => reference,
                    ExprKind::Call(Target::Builtin(CoreOp::LinDet), _) => !reference,
                    _ => false,
                })
                .unwrap();
            let value = match &mut node.ty {
                Type::Fun(_, out) => out.as_mut(),
                result => result,
            };
            let Type::Result(ok, _) = value else {
                panic!("expected a checked fallible determinant")
            };
            **ok = Type::Prim(Prim::Q);
            let diagnostic = validate(&forged).unwrap_err();
            assert!(
                diagnostic.message.contains("HIR lin.det signature"),
                "{diagnostic}"
            );
        }
    }
    #[test]
    fn forged_string_arithmetic_witnesses_are_rejected() {
        let base = checked_hir(
            r#"a := + "x" "y"; b := +/ ["z"];
                add:s->s->s := &+; cat:[s]->s := &+/;"#,
        );
        validate(&base).unwrap();
        for op in [CoreOp::Add, CoreOp::Sum] {
            let mut forged = base.clone();
            let call = forged
                .arena
                .iter_mut()
                .find(|node| matches!(node.kind, ExprKind::Call(Target::Builtin(actual), _) if actual == op))
                .unwrap();
            let at = call.span;
            call.ty = Type::Prim(Prim::Z);
            if op == CoreOp::Add {
                call.evidence = Some(Operation::Numeric {
                    operator: "+".into(),
                    result: call.ty.clone(),
                });
            }
            let diagnostic = validate(&forged).unwrap_err();
            assert!(
                diagnostic.message.contains("HIR string monoid signature"),
                "{diagnostic}"
            );
            assert_eq!(diagnostic.structured().unwrap().primary, at);

            let mut forged = base.clone();
            let reference = forged
                .arena
                .iter_mut()
                .find(|node| matches!(node.kind, ExprKind::Reference(Target::Builtin(actual)) if actual == op))
                .unwrap();
            let Type::Fun(first, _) = &mut reference.ty else {
                panic!("a checked reference must have a function type");
            };
            **first = Type::Prim(Prim::Z);
            let at = reference.span;
            let diagnostic = validate(&forged).unwrap_err();
            assert!(
                diagnostic.message.contains("HIR string monoid signature"),
                "{diagnostic}"
            );
            assert_eq!(diagnostic.structured().unwrap().primary, at);
        }
    }

    #[test]
    fn forged_complex_arithmetic_and_projections_are_rejected() {
        let base = checked_hir(
            r#"<<"cx"; a := cx.make 1 2; b := + a a;
                f:cx->cx->cx := &/; re:cx->r := &cx.re;"#,
        );
        validate(&base).unwrap();
        for variant in [CoreOp::Add, CoreOp::Div, CoreOp::CxRe] {
            let mut forged = base.clone();
            let node = forged
                .arena
                .iter_mut()
                .find(|node| match node.kind {
                    ExprKind::Reference(Target::Builtin(op))
                    | ExprKind::Call(Target::Builtin(op), _) => op == variant,
                    _ => false,
                })
                .unwrap();
            let real = Type::Prim(Prim::R);
            match (&mut node.kind, &mut node.ty) {
                (ExprKind::Call(_, _), ty) => {
                    *ty = real.clone();
                    let Some(Operation::Numeric { result, .. }) = &mut node.evidence else {
                        panic!("expected arithmetic witness")
                    };
                    *result = real;
                }
                (ExprKind::Reference(_), Type::Fun(first, _)) => **first = real,
                _ => panic!("expected a checked complex operation"),
            }
            let diagnostic = validate(&forged).unwrap_err();
            assert!(
                diagnostic.message.contains("HIR complex arithmetic")
                    || diagnostic.message.contains("HIR cx.re signature"),
                "{diagnostic}"
            );
        }
    }
}
