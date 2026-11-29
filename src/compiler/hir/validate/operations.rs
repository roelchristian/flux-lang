//! Static operation signatures and schema witnesses.
use super::{builtins, invalid, CoreOp, Error, HirProgram, Prim, Span, TableSchema, Type};

pub(super) fn mathesis_signature(
    spec: &builtins::Builtin,
    inputs: &[&Type],
    output: &Type,
    span: Span,
) -> Result<(), Error> {
    use builtins::MathType;
    let signature = spec
        .math_signature()
        .expect("checked Mathesis registry entry");
    if *output == Type::Never && inputs.contains(&&Type::Never) {
        return Ok(());
    }
    let (shape, elements) = spec
        .math_operands(inputs)
        .map_err(|reason| invalid(span, reason))?;
    let numeric = elements
        .iter()
        .zip(signature.inputs)
        .find_map(|(&ty, param)| match (param, ty) {
            (MathType::T, ty) => Some(ty),
            (MathType::SeqT | MathType::SeqAny | MathType::SeqEq, Type::Seq(item)) => {
                Some(item.as_ref())
            }
            (&param, ty) if spec.statistical_series(param) => ty.array_element(),
            _ => None,
        })
        .unwrap_or(&Type::Prim(Prim::Unit));
    let bad = || {
        invalid(
            span,
            format!(
                "HIR {} signature disagrees with checked types",
                spec.canonical
            ),
        )
    };
    if signature.inputs.iter().any(|p| p.numeric_parameter())
        && !matches!(
            numeric,
            Type::Var(_) | Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R)
        )
    {
        return Err(bad());
    }
    for (&actual, &param) in elements.iter().zip(signature.inputs) {
        if spec.statistical_series(param) {
            if let Some(item) = actual.array_element() {
                if item != numeric {
                    return Err(bad());
                }
                continue;
            }
        }
        let expected = param.instantiate(numeric).ok_or_else(bad)?;
        if param == MathType::Options {
            let (Type::Record(actual), Type::Record(expected)) = (actual, &expected) else {
                return Err(bad());
            };
            if actual.tail.is_some()
                || actual.fields.len() != expected.fields.len()
                || !expected
                    .fields
                    .iter()
                    .all(|field| actual.fields.contains(field))
            {
                return Err(bad());
            }
        } else if *actual != expected {
            return Err(bad());
        }
    }
    if signature
        .output
        .instantiate(numeric)
        .map(|ty| shape.wrap(ty))
        .as_ref()
        != Some(output)
    {
        return Err(bad());
    }
    Ok(())
}

pub(super) fn algebra_signature(
    spec: &builtins::Builtin,
    inputs: &[&Type],
    output: &Type,
    span: Span,
) -> Result<(), Error> {
    use builtins::AlgebraInput;
    if *output == Type::Never && inputs.contains(&&Type::Never) {
        return Ok(());
    }
    let signature = spec
        .algebra_signature()
        .expect("checked Algebra registry entry");
    let bad = || {
        invalid(
            span,
            format!(
                "HIR {} signature disagrees with checked types",
                spec.canonical
            ),
        )
    };
    let numeric = signature
        .inputs
        .iter()
        .zip(inputs)
        .find(|(param, _)| **param == AlgebraInput::DenseNumber)
        .map(|(_, ty)| ty.array_element().ok_or_else(bad))
        .transpose()?
        .unwrap_or(&Type::Prim(Prim::Unit));
    if signature.inputs.contains(&AlgebraInput::DenseNumber)
        && !matches!(
            numeric,
            Type::Var(_) | Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R)
        )
    {
        return Err(bad());
    }
    if signature
        .inputs
        .iter()
        .zip(inputs)
        .any(|(&param, &actual)| param.instantiate(numeric) != *actual)
    {
        return Err(bad());
    }
    let expected = signature.output(numeric).ok_or_else(bad)?;
    match (&expected, output) {
        // The runtime returns factors in a fixed field order, but may be
        // referenced through a closed structural annotation with reordered fields.
        (Type::Result(value, e), Type::Result(actual, a)) if e == a => {
            if let (Type::Record(expected), Type::Record(actual)) = (&**value, &**actual) {
                if expected.tail == actual.tail
                    && expected.fields.len() == actual.fields.len()
                    && expected
                        .fields
                        .iter()
                        .all(|field| actual.fields.contains(field))
                {
                    return Ok(());
                }
            }
        }
        _ => {}
    }
    if expected != *output {
        return Err(bad());
    }
    Ok(())
}

fn text_shaped(ty: &Type) -> bool {
    let text = Type::Prim(Prim::S);
    *ty == text
        || matches!(ty, Type::Seq(item) if **item == text)
        || ty.array_element() == Some(&text)
}

pub(super) fn text_monoid_signature(
    op: CoreOp,
    inputs: &[&Type],
    output: &Type,
    span: Span,
) -> Result<(), Error> {
    let text = Type::Prim(Prim::S);
    if !matches!(op, CoreOp::Add | CoreOp::Sum)
        || !(text_shaped(output) || inputs.iter().any(|ty| text_shaped(ty)))
        || (*output == Type::Never && inputs.contains(&&Type::Never))
    {
        return Ok(());
    }
    let valid = match (op, inputs) {
        (CoreOp::Add, [left, right]) => **left == text && **right == text,
        (CoreOp::Sum, [Type::Seq(item)]) => **item == text,
        _ => false,
    };
    if !valid || *output != text {
        return Err(invalid(
            span,
            "HIR string monoid signature disagrees with checked types",
        ));
    }
    Ok(())
}

pub(super) fn is_complex_arithmetic(op: CoreOp) -> bool {
    matches!(op, CoreOp::Add | CoreOp::Sub | CoreOp::Mul | CoreOp::Div)
}

pub(super) fn complex_arithmetic_signature(
    input: [&Type; 2],
    output: &Type,
    span: Span,
) -> Result<(), Error> {
    use crate::builtins::MathShape;
    use crate::hir::LiftMode;

    let parts = input.map(|ty| MathShape::of(ty).inner(ty).expect("one-layer shape"));
    let cx = Type::Prim(Prim::Cx);
    if !parts.contains(&&cx) && MathShape::of(output).inner(output) != Some(&cx) {
        return Ok(());
    }
    if *output == Type::Never && parts.contains(&&Type::Never) {
        return Ok(());
    }
    let bad = || {
        invalid(
            span,
            "HIR complex arithmetic requires homogeneous complex operands",
        )
    };
    if parts != [&cx, &cx] {
        return Err(bad());
    }
    let shape = match LiftMode::for_operands(input[0], Some(input[1])).map_err(|_| bad())? {
        LiftMode::Scalar => MathShape::Scalar,
        LiftMode::LeftSequence | LiftMode::RightSequence | LiftMode::Pairwise => {
            MathShape::Sequence
        }
        LiftMode::LeftArray | LiftMode::RightArray | LiftMode::ArrayPair => MathShape::Dense,
    };
    if *output != shape.wrap(cx) {
        return Err(bad());
    }
    Ok(())
}

pub(super) fn layout_matches(p: &HirProgram, mut ty: &Type, witness: Option<&TableSchema>) -> bool {
    while let Type::Action(out) | Type::Result(out, _) | Type::Fun(_, out) = ty {
        ty = out;
    }
    let row = match ty {
        Type::Table(row) => Some(row.as_ref()),
        _ => ty.query_row(),
    };
    if let Some(row) = row {
        match row {
            Type::Record(row) if row.tail.is_none() => {
                return matches!(witness, Some(TableSchema::Named(fields)) if fields == &row.fields);
            }
            Type::Tuple(row) => {
                return matches!(witness, Some(TableSchema::Positional(fields)) if fields == row);
            }
            ty if ty.nominal_parts().is_some() => {
                return match p.nominal_layout(ty) {
                    Some(layout) => Some(layout.as_ref()) == witness,
                    None => {
                        witness.is_none()
                            && ty
                                .nominal_parts()
                                .is_some_and(|(id, _)| !p.nominal_schemas.contains_key(id))
                    }
                };
            }
            _ => {}
        }
    }
    witness.is_none()
}

fn is_tensor_operation(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        ArrayRankMap
            | ArrayRankPair
            | ArrayStack
            | ArrayReduceAxes
            | ArrayFoldAxes
            | ArrayContract
            | ArrayGather
            | ArrayScatter
            | ArrayWindow
            | ArrayWindowMap
            | ArrayConvolve
    )
}

fn tensor_signature(op: CoreOp, inputs: &[&Type], output: &Type) -> Option<bool> {
    use CoreOp::*;
    let natural = |ty: &Type| *ty == Type::Prim(Prim::N);
    let axes = |ty: &Type| matches!(ty, Type::Seq(n) if natural(n));
    let same_array = |ty: &Type, elem: &Type| {
        ty.array_element()
            .is_some_and(|actual| relational_same(actual, elem))
    };
    Some(match (op, inputs) {
        (ArrayRankMap, [k, callback, array]) => {
            let (cell, result) = fun_type(callback)?;
            natural(k) && same_array(cell, array.array_element()?) && same_array(output, result)
        }
        (ArrayRankPair, [ranks, callback, left, right]) => {
            let (left_cell, rest) = fun_type(callback)?;
            let (right_cell, result) = fun_type(rest)?;
            axes(ranks)
                && same_array(left_cell, left.array_element()?)
                && same_array(right_cell, right.array_element()?)
                && same_array(output, result)
        }
        (ArrayStack, [shape, array]) => {
            axes(shape) && same_array(output, array.array_element()?.array_element()?)
        }
        (ArrayReduceAxes, [order, callback, array]) => {
            let item = array.array_element()?;
            let (a, rest) = fun_type(callback)?;
            let (b, result) = fun_type(rest)?;
            axes(order)
                && relational_same(a, item)
                && relational_same(b, item)
                && relational_same(result, item)
                && matches!(output.array_element(), Some(Type::Optional(out))
                            if relational_same(out, item))
        }
        (ArrayFoldAxes, [order, callback, seed, array]) => {
            let item = array.array_element()?;
            let (a, rest) = fun_type(callback)?;
            let (b, result) = fun_type(rest)?;
            axes(order)
                && relational_same(a, seed)
                && relational_same(b, item)
                && relational_same(result, seed)
                && same_array(output, seed)
        }
        (ArrayContract, [left_axes, right_axes, left, right]) => {
            axes(left_axes)
                && axes(right_axes)
                && tensor_number(
                    left.array_element()?,
                    right.array_element()?,
                    output.array_element()?,
                )
        }
        (ArrayConvolve, [order, kernel, array]) => {
            axes(order)
                && tensor_number(
                    kernel.array_element()?,
                    array.array_element()?,
                    output.array_element()?,
                )
        }
        (ArrayGather, [axis, indices, array]) => {
            let elem = array.array_element()?;
            natural(axis)
                && axes(indices)
                && matches!(output, Type::Optional(out) if same_array(out, elem))
        }
        (ArrayScatter, [axis, indices, replacements, array]) => {
            let elem = array.array_element()?;
            natural(axis)
                && axes(indices)
                && same_array(replacements, elem)
                && matches!(output, Type::Optional(out) if same_array(out, elem))
        }
        (ArrayWindow, [order, widths, array]) => {
            axes(order) && axes(widths) && same_array(output, array.array_element()?)
        }
        (ArrayWindowMap, [order, widths, callback, array]) => {
            let (cell, result) = fun_type(callback)?;
            axes(order)
                && axes(widths)
                && same_array(cell, array.array_element()?)
                && same_array(output, result)
        }
        _ => false,
    })
}

fn tensor_number(left: &Type, right: &Type, out: &Type) -> bool {
    use builtins::Numeric;
    // An unresolved class-constrained instance is homogeneous. A concrete
    // instance must carry exactly the same domain as ordinary multiplication.
    if matches!(left, Type::Var(_)) {
        return left == right && left == out;
    }
    let domain = |ty: &Type| match ty {
        Type::Prim(Prim::N) => Some(Numeric::N),
        Type::Prim(Prim::Z) => Some(Numeric::Z),
        Type::Prim(Prim::Q) => Some(Numeric::Q),
        Type::Prim(Prim::D) => Some(Numeric::D),
        Type::Prim(Prim::R) => Some(Numeric::R),
        _ => None,
    };
    match (domain(left), domain(right), domain(out)) {
        (Some(a), Some(b), Some(result)) => builtins::promote(a, b) == Some(result),
        _ => false,
    }
}

pub(super) fn is_new_dense_operation(op: CoreOp) -> bool {
    use CoreOp::*;
    is_tensor_operation(op)
        || matches!(
            op,
            ArrayForm
                | ArrayAxes
                | ArraySection
                | ArrayReduce
                | ArrayFold
                | ArrayScanAxis
                | ArrayDot
                | ArrayMatMul
                | ArrayDiag
        )
}

// Check the collection kinds used for both direct and first-class dispatch.
// Ranks, dimensions and promotion have their own runtime and inference rules.
pub(super) fn dense_signature(
    op: CoreOp,
    inputs: &[&Type],
    output: &Type,
    at: Span,
) -> Result<(), Error> {
    use CoreOp::*;
    if is_tensor_operation(op) {
        if (*output == Type::Never && inputs.contains(&&Type::Never))
            || tensor_signature(op, inputs, output) == Some(true)
        {
            return Ok(());
        }
        return Err(invalid(
            at,
            "HIR tensor operation disagrees with its checked signature",
        ));
    }
    if *output == Type::Never {
        return Ok(());
    }
    let natural = |ty: &Type| *ty == Type::Prim(Prim::N);
    let dimensions = |ty: &Type| matches!(ty, Type::Seq(n) if natural(n));
    let numeric = |ty: &Type| {
        matches!(
            ty,
            Type::Var(_) | Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R)
        )
    };
    let array = |ty: &Type| ty.array_element().is_some();
    let checked = match (op, inputs) {
        (ArrayForm, [shape, items]) => {
            dimensions(shape) && (matches!(items, Type::Seq(_)) || array(items)) && array(output)
        }
        (ArrayAxes, [order, input]) => dimensions(order) && array(input) && array(output),
        (ArraySection, [starts, counts, input]) => {
            dimensions(starts) && dimensions(counts) && array(input) && array(output)
        }
        (ArrayReduce, [axis, _, input]) => {
            natural(axis)
                && array(input)
                && matches!(output.array_element(), Some(Type::Optional(_)))
        }
        (ArrayFold | ArrayScanAxis, [axis, _, _, input]) => {
            natural(axis) && array(input) && array(output)
        }
        (ArrayDot | ArrayMatMul, [left, right]) => {
            left.array_element().is_some_and(numeric)
                && right.array_element().is_some_and(numeric)
                && if op == ArrayDot {
                    numeric(output)
                } else {
                    output.array_element().is_some_and(numeric)
                }
        }
        (ArrayDiag, [input]) => array(input) && array(output),
        _ => false,
    };
    if !checked {
        return Err(invalid(
            at,
            "HIR dense-array operation disagrees with its checked signature",
        ));
    }
    Ok(())
}

/// Structural type identity for callback signatures. Ordered layouts are
/// separately checked by layout_matches, so record labels compare by name.
pub(super) fn relational_same(left: &Type, right: &Type) -> bool {
    match (left, right) {
        (Type::Record(a), Type::Record(b)) => {
            a.tail == b.tail
                && a.fields.len() == b.fields.len()
                && a.fields.iter().all(|(name, ty)| {
                    b.fields
                        .iter()
                        .any(|(other, item)| name == other && relational_same(ty, item))
                })
        }
        (Type::Table(a), Type::Table(b))
        | (Type::Seq(a), Type::Seq(b))
        | (Type::Optional(a), Type::Optional(b))
        | (Type::Action(a), Type::Action(b)) => relational_same(a, b),
        (Type::Tuple(a), Type::Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(l, r)| relational_same(l, r))
        }
        (Type::Applied(a, args), Type::Applied(b, other)) => {
            a == b
                && args.len() == other.len()
                && args.iter().zip(other).all(|(l, r)| relational_same(l, r))
        }
        (Type::Fun(a, b), Type::Fun(c, d))
        | (Type::Result(a, b), Type::Result(c, d))
        | (Type::Dict(a, b), Type::Dict(c, d)) => relational_same(a, c) && relational_same(b, d),
        _ => left == right,
    }
}
pub(super) fn uses_contextual_signature(op: CoreOp) -> bool {
    use CoreOp::*;
    op.context_combinator()
        || op.sequence_window_map()
        || matches!(
            op,
            Map | OptMap
                | OptBind
                | ResMap
                | ResBind
                | ResOk
                | ResultSuccess
                | ResultFailure
                | Iterate
        )
}

pub(super) fn contextual_signature(
    op: CoreOp,
    inputs: &[&Type],
    output: &Type,
    span: Span,
) -> Result<(), Error> {
    use CoreOp::*;
    if *output == Type::Never && inputs.contains(&&Type::Never) {
        return Ok(());
    }
    let contextual =
        |ty: &Type| matches!(ty, Type::Optional(_) | Type::Result(..) | Type::Action(_));
    if op == Map {
        let needs_dispatch = |ty: &Type| contextual(ty) || ty.stream_element().is_some();
        if !inputs.get(1).is_some_and(|ty| needs_dispatch(ty)) && !needs_dispatch(output) {
            // Other existing overloads keep their present validator. Action
            // and stream mapping have their own admitted operation identities.
            return Ok(());
        }
    }
    let same = |actual: Option<&Type>, expected: &Type| {
        actual.is_some_and(|ty| relational_same(ty, expected))
    };
    let unary = |function: &Type, input: &Type, output: &Type| {
        fun_type(function)
            .is_some_and(|(a, b)| relational_same(a, input) && relational_same(b, output))
    };
    let valid = match (op, inputs, output) {
        (ResultSuccess, [item], Type::Result(ok, _)) => relational_same(item, ok),
        (ResultFailure, [item], Type::Result(_, err)) => relational_same(item, err),
        (ResOk, [Type::Result(..)], Type::Prim(Prim::B)) => true,
        (Map | OptMap, [Type::Fun(a, b), Type::Optional(incoming)], Type::Optional(outgoing)) => {
            relational_same(a, incoming) && relational_same(b, outgoing)
        }
        (
            Map | ResMap,
            [Type::Fun(a, b), Type::Result(incoming, old)],
            Type::Result(outgoing, new),
        ) => {
            relational_same(a, incoming)
                && relational_same(b, outgoing)
                && relational_same(old, new)
        }
        (OptBind, [Type::Fun(a, b), Type::Optional(incoming)], Type::Optional(_)) => {
            relational_same(a, incoming) && relational_same(b, output)
        }
        (ResBind, [Type::Fun(a, b), Type::Result(incoming, old)], Type::Result(_, new)) => {
            relational_same(a, incoming) && relational_same(b, output) && relational_same(old, new)
        }
        (
            SequenceWindowMap | SequenceBlockMap,
            [Type::Prim(Prim::N), callback, source @ Type::Seq(_)],
            Type::Seq(out),
        )
        | (PrefixWindowMap | SuffixWindowMap, [callback, source @ Type::Seq(_)], Type::Seq(out)) => {
            unary(callback, source, out)
        }
        (Iterate, [Type::Prim(Prim::N), callback, seed], out) => {
            relational_same(seed, out) && unary(callback, seed, out)
        }
        (ActionPure, [value], Type::Action(out)) => relational_same(value, out),
        (ActionMap, [Type::Fun(input, mapped), Type::Action(source)], Type::Action(output)) => {
            relational_same(input, source) && relational_same(mapped, output)
        }
        (ActionAp, [Type::Action(fun), Type::Action(arg)], Type::Action(out)) => {
            unary(fun, arg, out)
        }
        (ActionBind, [Type::Fun(input, mapped), Type::Action(source)], Type::Action(_)) => {
            relational_same(input, source) && relational_same(mapped, output)
        }
        (ActionCollect, [Type::Seq(items)], Type::Action(out)) => match items.as_ref() {
            Type::Action(item) => same(seq_type(out), item),
            _ => false,
        },
        (ActionTraverse, [Type::Fun(input, next), Type::Seq(source)], Type::Action(out)) => {
            match next.as_ref() {
                Type::Action(mapped) => {
                    relational_same(input, source) && same(seq_type(out), mapped)
                }
                _ => false,
            }
        }
        (
            ActionMapResult | ActionBindResult,
            [Type::Fun(input, next), Type::Action(source)],
            Type::Action(out),
        ) => match (source.as_ref(), out.as_ref()) {
            (Type::Result(incoming, old), Type::Result(outgoing, new)) => {
                let callback_output = if op == ActionMapResult {
                    outgoing
                } else {
                    output
                };
                relational_same(input, incoming)
                    && relational_same(old, new)
                    && relational_same(next, callback_output)
            }
            _ => false,
        },
        (ActionTraverseResult, [Type::Fun(input, next), Type::Seq(source)], Type::Action(out)) => {
            match (next.as_ref(), out.as_ref()) {
                (Type::Action(mapped), Type::Result(items, error)) => match mapped.as_ref() {
                    Type::Result(item, current) => {
                        relational_same(input, source)
                            && same(seq_type(items), item)
                            && relational_same(current, error)
                    }
                    _ => false,
                },
                _ => false,
            }
        }
        (OptAp, [Type::Optional(fun), Type::Optional(arg)], Type::Optional(out)) => {
            unary(fun, arg, out)
        }
        (OptCollect, [Type::Seq(items)], Type::Optional(out)) => match items.as_ref() {
            Type::Optional(item) => same(seq_type(out), item),
            _ => false,
        },
        (OptTraverse, [Type::Fun(input, next), Type::Seq(source)], Type::Optional(out)) => {
            match next.as_ref() {
                Type::Optional(mapped) => {
                    relational_same(input, source) && same(seq_type(out), mapped)
                }
                _ => false,
            }
        }
        (
            ResAp,
            [Type::Result(fun, first), Type::Result(arg, second)],
            Type::Result(out, error),
        ) => {
            unary(fun, arg, out) && relational_same(first, error) && relational_same(second, error)
        }
        (ResCollect, [Type::Seq(items)], Type::Result(out, error)) => match items.as_ref() {
            Type::Result(item, incoming) => {
                same(seq_type(out), item) && relational_same(error, incoming)
            }
            _ => false,
        },
        (ResTraverse, [Type::Fun(input, next), Type::Seq(source)], Type::Result(out, error)) => {
            match next.as_ref() {
                Type::Result(mapped, current) => {
                    relational_same(input, source)
                        && same(seq_type(out), mapped)
                        && relational_same(current, error)
                }
                _ => false,
            }
        }
        (ResBimap, [success, failure, Type::Result(input, err)], Type::Result(output, error)) => {
            unary(success, input, output) && unary(failure, err, error)
        }
        (SeqAp, [Type::Seq(fun), Type::Seq(arg)], Type::Seq(out)) => unary(fun, arg, out),
        (SeqBind, [Type::Fun(input, next), Type::Seq(source)], Type::Seq(_)) => {
            relational_same(input, source) && relational_same(next, output)
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(invalid(
            span,
            "HIR contextual operation disagrees with its checked signature",
        ))
    }
}

fn table_type(ty: &Type) -> Option<&Type> {
    if let Type::Table(row) = ty {
        Some(row)
    } else {
        None
    }
}
fn fun_type(ty: &Type) -> Option<(&Type, &Type)> {
    if let Type::Fun(a, b) = ty {
        Some((a, b))
    } else {
        None
    }
}
fn seq_type(ty: &Type) -> Option<&Type> {
    if let Type::Seq(item) = ty {
        Some(item)
    } else {
        None
    }
}
pub(super) fn structured_signature(
    op: CoreOp,
    inputs: &[&Type],
    output: &Type,
    span: Span,
) -> Result<(), Error> {
    use CoreOp::*;
    if *output == Type::Never && inputs.contains(&&Type::Never) {
        return Ok(());
    }
    let fail = || {
        invalid(
            span,
            "HIR relational or structured I/O signature disagrees with checked types",
        )
    };
    let same =
        |actual: Option<&Type>, t: &Type| actual.is_some_and(|item| relational_same(item, t));
    let primitive = |p| Type::Prim(p);
    let admitted = (|| -> Option<bool> {
        if op.structured_io() {
            let Type::Action(action) = output else {
                return None;
            };
            let Type::Result(ok, err) = action.as_ref() else {
                return None;
            };
            let error_id = crate::standard_errors::owner_id("dataerr")?;
            if !matches!(err.as_ref(), Type::Nominal(id) if id.id == error_id && id.name == "dataerr")
                || *inputs.first()? != &primitive(Prim::S)
            {
                return None;
            }
            return Some(match op {
                ArrowRead | ParquetRead => table_type(ok).is_some(),
                ArrowFold => {
                    let (seed, application) = fun_type(inputs.get(2)?)?;
                    let (table, result) = fun_type(application)?;
                    table_type(table).is_some()
                        && relational_same(inputs[1], seed)
                        && relational_same(seed, result)
                        && relational_same(ok, result)
                }
                _ => ok.as_ref() == &primitive(Prim::Unit) && table_type(inputs.get(1)?).is_some(),
            });
        }
        match op {
            QueryFrom => Some(same(output.query_row(), table_type(inputs[0])?)),
            QueryJoin | QueryLeft | QuerySemi | QueryAnti => {
                let a = inputs[2].query_row()?;
                let b = inputs[3].query_row()?;
                let (left, k1) = fun_type(inputs[0])?;
                let (right, k2) = fun_type(inputs[1])?;
                if !relational_same(a, left)
                    || !relational_same(b, right)
                    || !relational_same(k1, k2)
                {
                    return None;
                }
                let output_row = match op {
                    QueryJoin => Type::Tuple(vec![a.clone(), b.clone()]),
                    QueryLeft => Type::Tuple(vec![a.clone(), Type::Optional(Box::new(b.clone()))]),
                    _ => a.clone(),
                };
                Some(same(output.query_row(), &output_row))
            }
            _ => {
                let row = inputs.last()?.query_row()?;
                Some(match op {
                    QueryMaterialize => same(table_type(output), row),
                    QueryExplain => output == &primitive(Prim::S),
                    QueryProfile => {
                        let Type::Record(record) = output else {
                            return None;
                        };
                        let fields = [
                            ("plan", primitive(Prim::S)),
                            ("rows", primitive(Prim::N)),
                            ("work", primitive(Prim::N)),
                            ("table", Type::Table(Box::new(row.clone()))),
                        ];
                        record.tail.is_none()
                            && record.fields.len() == fields.len()
                            && fields.iter().all(|(label, expected)| {
                                record.fields.iter().any(|(name, ty)| {
                                    name == label && relational_same(ty, expected)
                                })
                            })
                    }
                    QueryLimit => inputs[0] == &primitive(Prim::N) && same(output.query_row(), row),
                    QueryDistinct => same(output.query_row(), row),
                    QuerySelect | QueryFilter | QuerySort | QueryAggregate => {
                        let (a, b) = fun_type(inputs[0])?;
                        if !relational_same(a, row) {
                            return None;
                        }
                        match op {
                            QuerySelect => same(output.query_row(), b),
                            QueryFilter => {
                                b == &primitive(Prim::B) && same(output.query_row(), row)
                            }
                            QuerySort => {
                                inputs[1] == &primitive(Prim::B) && same(output.query_row(), row)
                            }
                            _ => {
                                let (key, rest) = fun_type(inputs[1])?;
                                let (table, result) = fun_type(rest)?;
                                relational_same(key, b)
                                    && same(table_type(table), row)
                                    && same(output.query_row(), result)
                            }
                        }
                    }
                    QueryWindow | QueryReshape => {
                        let (source, mapped) = fun_type(inputs[0])?;
                        if !same(table_type(source), row) {
                            return None;
                        }
                        if op == QueryWindow {
                            let result = Type::Tuple(vec![row.clone(), seq_type(mapped)?.clone()]);
                            same(output.query_row(), &result)
                        } else {
                            same(output.query_row(), table_type(mapped)?)
                        }
                    }
                    _ => false,
                })
            }
        }
    })();
    if admitted == Some(true) {
        Ok(())
    } else {
        Err(fail())
    }
}
