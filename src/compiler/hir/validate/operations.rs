//! Static operation signatures and schema witnesses.
use super::{builtins, invalid, CoreOp, Error, HirProgram, Prim, Span, TableSchema, Type};

pub(in crate::compiler::hir) fn mathesis_signature(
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
            (&param, ty) if spec.mathematical_series(param) => ty.array_element(),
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
        if spec.mathematical_series(param) {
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
    if spec.math_output(shape, numeric).as_ref() != Some(output) {
        return Err(bad());
    }
    Ok(())
}

/// Independently verify both the converted element and the outer container.
pub(super) fn complex_conversion_signature(
    capabilities: &super::capabilities::CheckedCapabilities<'_>,
    input: &Type,
    output: &Type,
    at: Span,
) -> Result<(), Error> {
    let bad = || invalid(at, "HIR :cx conversion disagrees with checked result type");
    if *input == Type::Never || *output == Type::Never {
        return if input == output { Ok(()) } else { Err(bad()) };
    }
    let complex = Type::Prim(Prim::Cx);
    let item = match input {
        Type::Seq(item) if matches!(output, Type::Seq(out) if **out == complex) => item,
        input if input.array_element().is_some() && output.array_element() == Some(&complex) => {
            input.array_element().expect("dense input")
        }
        input
            if input.array_element().is_none()
                && !matches!(input, Type::Seq(_))
                && output == &complex =>
        {
            input
        }
        _ => return Err(bad()),
    };
    if item == &complex {
        Ok(())
    } else {
        capabilities.require(crate::types::Class::Num, item, at)
    }
}

pub(in crate::compiler::hir) fn algebra_signature(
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
    if signature.inputs.len() != inputs.len()
        || signature
            .inputs
            .iter()
            .zip(inputs)
            .any(|(&param, &actual)| !param.admits(numeric, actual))
        || !signature.admits_output(numeric, output)
    {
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
    matches!(
        op,
        CoreOp::Add | CoreOp::Sub | CoreOp::Mul | CoreOp::Div | CoreOp::Pow
    )
}

pub(super) fn complex_arithmetic_signature(
    op: CoreOp,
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
    let (rhs, diagnostic) = if op == CoreOp::Pow {
        (
            Type::Prim(Prim::N),
            "HIR complex power requires a complex base and natural exponent",
        )
    } else {
        (
            cx.clone(),
            "HIR complex arithmetic requires homogeneous complex operands",
        )
    };
    let bad = || invalid(span, diagnostic);
    if parts != [&cx, &rhs] {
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
            | ArrayRankMany
            | ArrayCartesianMany
            | ArrayStack
            | ArrayReduceAxes
            | ArrayFoldAxes
            | ArrayContract
            | ArrayDerivedContract
            | ArrayGather
            | ArrayScatter
            | ArrayWindow
            | ArrayWindowMap
            | ArrayConvolve
    )
}

pub(super) fn tensor_signature(op: CoreOp, inputs: &[&Type], output: &Type) -> Option<bool> {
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
        (ArrayRankMany, [ranks, callback, inputs]) => {
            let Type::Tuple(inputs) = inputs else {
                return Some(false);
            };
            if !(3..=crate::core::applicatio::MAX_ALIGNED_WIDTH).contains(&inputs.len()) {
                return Some(false);
            }
            let mut result = *callback;
            let mut valid = axes(ranks);
            for array in inputs {
                let (cell, rest) = fun_type(result)?;
                valid &= same_array(cell, array.array_element()?);
                result = rest;
            }
            valid && same_array(output, result)
        }
        (ArrayCartesianMany, [callback, inputs]) => {
            let Type::Tuple(inputs) = inputs else {
                return Some(false);
            };
            if !(2..=crate::core::applicatio::MAX_ALIGNED_WIDTH).contains(&inputs.len()) {
                return Some(false);
            }
            let mut result = *callback;
            let mut valid = true;
            for array in inputs {
                let (cell, rest) = fun_type(result)?;
                valid &= relational_same(cell, array.array_element()?);
                result = rest;
            }
            valid && same_array(output, result)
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
        (ArrayDerivedContract, [left_axes, right_axes, reduce, pair, left, right]) => {
            let (a, rest) = fun_type(pair)?;
            let (b, item) = fun_type(rest)?;
            let (r, rest) = fun_type(reduce)?;
            let (other, out) = fun_type(rest)?;
            axes(left_axes)
                && axes(right_axes)
                && relational_same(a, left.array_element()?)
                && relational_same(b, right.array_element()?)
                && relational_same(r, item)
                && relational_same(other, item)
                && relational_same(out, item)
                && matches!(output.array_element(), Some(Type::Optional(t)) if relational_same(t, item))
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
        (ArrayDot | ArrayMatMul, [left, right]) => {
            let result = if op == ArrayDot {
                output
            } else {
                output.array_element()?
            };
            tensor_number(left.array_element()?, right.array_element()?, result)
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
            MaterializeSequence
                | ArrayForm
                | ArrayRavel
                | ArrayGet
                | ArrayAt
                | ArrayReshape
                | ArrayAxes
                | ArraySection
                | ArrayReduce
                | ArraySumAxis
                | ArraySumAxes
                | ArrayFold
                | ArrayScanAxis
                | InclusiveScan
                | ArrayInclusiveScanAxis
                | ArrayDot
                | ArrayMatMul
                | ArrayDiag
        )
}

// Check the collection kinds used for both direct and first-class dispatch.
// Ranks, dimensions and promotion have their own runtime and inference rules.
pub(in crate::compiler::hir) fn dense_signature(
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
    if *output == Type::Never
        && (!matches!(
            op,
            MaterializeSequence | ArrayRavel | ArrayGet | InclusiveScan | ArrayInclusiveScanAxis
        ) || inputs.contains(&&Type::Never))
    {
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
    let reducer = |callback: &Type, item: &Type| match callback {
        Type::Fun(left, right) => match right.as_ref() {
            Type::Fun(right, result) => [left, right, result]
                .iter()
                .all(|ty| relational_same(ty, item)),
            _ => false,
        },
        _ => false,
    };
    let dense_reduce = |callback: &Type, input: &Type| {
        input.array_element().is_some_and(|item| {
            reducer(callback, item)
                && matches!(output.array_element(), Some(Type::Optional(out))
                    if relational_same(item, out))
        })
    };
    let dense_seeded = |callback: &Type, seed: &Type, input: &Type| {
        matches!(callback, Type::Fun(accumulator, rest)
            if relational_same(accumulator, seed)
                && matches!(rest.as_ref(), Type::Fun(item, result)
                    if relational_same(result, seed)
                        && input.array_element().is_some_and(|element| relational_same(item, element))))
            && output
                .array_element()
                .is_some_and(|out| relational_same(out, seed))
    };
    let checked = match (op, inputs) {
        (ArrayRavel, [input]) => input.array_element().is_some_and(
            |item| matches!(output, Type::Seq(actual) if relational_same(item, actual)),
        ),
        (ArrayAt, [coords, input]) => {
            dimensions(coords)
                && matches!(output, Type::Optional(item)
                    if input.array_element().is_some_and(|element| relational_same(element, item)))
        }
        (ArrayReshape, [shape, Type::Seq(items)]) => {
            dimensions(shape)
                && output
                    .array_element()
                    .is_some_and(|element| relational_same(items, element))
        }
        (ArrayGet, [coords, input]) => {
            dimensions(coords)
                && input
                    .array_element()
                    .is_some_and(|item| relational_same(item, output))
        }
        (InclusiveScan, [callback, input]) => match input {
            Type::Seq(item) => relational_same(input, output) && reducer(callback, item),
            _ => false,
        },
        (ArrayInclusiveScanAxis, [axis, callback, input]) => {
            natural(axis)
                && relational_same(input, output)
                && input
                    .array_element()
                    .is_some_and(|item| reducer(callback, item))
        }
        (ArrayForm, [shape, items]) => {
            dimensions(shape) && (matches!(items, Type::Seq(_)) || array(items)) && array(output)
        }
        (ArrayAxes, [order, input]) => {
            dimensions(order)
                && input
                    .array_element()
                    .zip(output.array_element())
                    .is_some_and(|(before, after)| relational_same(before, after))
        }
        (ArraySection, [starts, counts, input]) => {
            dimensions(starts) && dimensions(counts) && array(input) && array(output)
        }
        (ArraySumAxes, [axes, input]) => {
            dimensions(axes)
                && relational_same(input, output)
                && input.array_element().is_some_and(numeric)
        }
        (ArraySumAxis, [axis, input]) => {
            natural(axis)
                && relational_same(input, output)
                && input.array_element().is_some_and(numeric)
        }
        (ArrayReduce, [axis, callback, input]) => natural(axis) && dense_reduce(callback, input),
        (Reduce, [callback, input]) => dense_reduce(callback, input),
        (ArrayFold | ArrayScanAxis, [axis, callback, seed, input]) => {
            natural(axis) && dense_seeded(callback, seed, input)
        }
        (Fold | Scan | ArrayScan, [callback, seed, input]) => dense_seeded(callback, seed, input),
        (ArrayDot | ArrayMatMul, [left, right]) => {
            left.array_element().is_some_and(numeric)
                && right.array_element().is_some_and(numeric)
                && if op == ArrayDot {
                    numeric(output)
                } else {
                    output.array_element().is_some_and(numeric)
                }
        }
        (ArrayDiag, [input]) => input
            .array_element()
            .zip(output.array_element())
            .is_some_and(|(before, after)| relational_same(before, after)),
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
        (Type::Constructor(a), Type::Constructor(b)) => {
            super::capabilities::same_head(a.borrowed(), b.borrowed())
        }
        (Type::ApplyCtor(a, item), Type::ApplyCtor(b, other)) => {
            a == b && relational_same(item, other)
        }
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

fn table_type(ty: &Type) -> Option<&Type> {
    if let Type::Table(row) = ty {
        Some(row)
    } else {
        None
    }
}
pub(super) fn fun_type(ty: &Type) -> Option<(&Type, &Type)> {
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
    program: &HirProgram,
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
        if matches!(op, ClockNow | ClockMonotonic) {
            let Type::Action(action) = output else {
                return None;
            };
            let Type::Result(ok, err) = action.as_ref() else {
                return None;
            };
            let id = crate::standard_errors::owner_id("ioerr")?;
            let domain = if op == ClockNow { Prim::Z } else { Prim::N };
            return Some(
                inputs.is_empty()
                    && **ok == primitive(domain)
                    && matches!(err.as_ref(), Type::Nominal(owner) if owner.id == id && owner.name == "ioerr"),
            );
        }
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
                ArrowFold | ArrowFoldUntil => {
                    let (seed, application) = fun_type(inputs.get(2)?)?;
                    let (table, result) = fun_type(application)?;
                    table_type(table)?;
                    let accumulator = if op == ArrowFoldUntil {
                        let Type::Tuple(items) = result else {
                            return None;
                        };
                        let [accumulator, Type::Prim(Prim::B)] = items.as_slice() else {
                            return None;
                        };
                        if !matches!(
                            program.instance_schema(table).as_deref(),
                            Some(TableSchema::Named(fields)) if !fields.is_empty()
                        ) {
                            return None;
                        }
                        accumulator
                    } else {
                        result
                    };
                    relational_same(inputs[1], seed)
                        && relational_same(seed, accumulator)
                        && relational_same(ok, accumulator)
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
                    QuerySelect | QueryFilter | QuerySort | QuerySortAsc | QuerySortDesc
                    | QueryAggregate => {
                        let (a, b) = fun_type(inputs[0])?;
                        if !relational_same(a, row) {
                            return None;
                        }
                        match op {
                            QuerySelect => same(output.query_row(), b),
                            QueryFilter => {
                                b == &primitive(Prim::B) && same(output.query_row(), row)
                            }
                            QuerySortAsc | QuerySortDesc => same(output.query_row(), row),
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

#[cfg(test)]
mod polynomial_tests {
    use super::*;

    #[test]
    fn polynomium_independent_hir_checks_point_and_coefficient_carriers() {
        let span = Span::default();
        let z = Type::Prim(Prim::Z);
        let q = Type::Prim(Prim::Q);
        let seq = Type::Seq(Box::new(z.clone()));
        let dense = Type::dense_array(z.clone());
        let eval = builtins::for_operation(CoreOp::PolyEval).unwrap();
        for (point, output) in [(&z, &z), (&seq, &seq), (&dense, &dense)] {
            mathesis_signature(eval, &[&dense, point], output, span).unwrap();
        }
        for (points, result) in [
            (&dense, &seq),
            (&seq, &z),
            (&Type::Seq(Box::new(seq.clone())), &seq),
            (&Type::dense_array(q.clone()), &dense),
        ] {
            assert!(mathesis_signature(eval, &[&dense, points], result, span).is_err());
        }
        let mul = builtins::for_operation(CoreOp::PolyMul).unwrap();
        mathesis_signature(mul, &[&dense, &dense], &dense, span).unwrap();
        assert!(mathesis_signature(mul, &[&dense, &seq], &dense, span).is_err());
        assert!(mathesis_signature(mul, &[&dense, &dense], &seq, span).is_err());
        let integ = builtins::for_operation(CoreOp::PolyInteg).unwrap();
        mathesis_signature(integ, &[&dense], &Type::dense_array(q), span).unwrap();
        assert!(mathesis_signature(integ, &[&dense], &dense, span).is_err());
    }
}

#[cfg(test)]
mod distribution_grid_tests {
    use super::*;
    use builtins::MathType;

    #[test]
    fn independently_admit_outer_grid_result_and_reject_domain_or_carrier_substitution() {
        let span = Span::default();
        let real = Type::Prim(Prim::R);
        let dist = MathType::Distribution.instantiate(&real).unwrap();
        let dense = Type::dense_array(real.clone());
        let seq = Type::Seq(Box::new(real.clone()));
        for op in [
            CoreOp::DistPdf,
            CoreOp::DistCdf,
            CoreOp::DistSf,
            CoreOp::DistQuantile,
        ] {
            let spec = builtins::for_operation(op).unwrap();
            for points in [&real, &seq, &dense] {
                let expected = spec
                    .distribution_output(builtins::MathShape::of(points))
                    .unwrap();
                mathesis_signature(spec, &[&dist, points], &expected, span).unwrap();
                assert!(mathesis_signature(spec, &[&dist, points], points, span).is_err());
            }
            let result = spec
                .distribution_output(builtins::MathShape::Sequence)
                .unwrap();
            let nested = Type::Seq(Box::new(seq.clone()));
            let exact = Type::Seq(Box::new(Type::Prim(Prim::Z)));
            assert!(mathesis_signature(spec, &[&dist, &nested], &result, span).is_err());
            assert!(mathesis_signature(spec, &[&dist, &exact], &result, span).is_err());
            assert!(mathesis_signature(spec, &[&dist, &dense], &result, span).is_err());
        }
    }
}
