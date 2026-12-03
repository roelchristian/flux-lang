//! Collection operations used by the typed evaluator. The checker determines
//! admissible collection kinds and result types; this layer checks runtime
//! bounds and shapes, and carries the typed table layout into empty results.
use super::{
    as_bool, as_ratio, as_seq, collection, equal_metered, error, exact_binary, exact_i128,
    exact_index, find_key, invariant, key_metered, layout, order, rational, resources, wrap_shared,
    CoreOp, Domain, Eval, NumericResult, Rc, Span, TableSchema, Type, R, V,
};
use crate::hir_eval::resources::{SharedValues, TrackedVec};
use num_integer::Integer;
use num_traits::{Signed, ToPrimitive, Zero};
use std::collections::HashSet;

const DISTINCT_LIMIT: usize = 8192;

fn exact(n: i128) -> V {
    exact_i128(n, Domain::Rational)
}

fn some(v: V) -> V {
    V::Optional(Some(Rc::new(v)))
}

fn index(v: &V, span: Span) -> R<usize> {
    exact_index(v).map_err(|e| error(span, e))
}

fn fold_scan(eval: &mut Eval<'_>, args: &[V], ty: &Type, scan: bool, span: Span) -> R<V> {
    let [f, mut acc, sequence] = [args[0].clone(), args[1].clone(), args[2].clone()];
    let items = as_seq(&sequence).map_err(|e| error(span, e))?;
    let mut prefix = if scan {
        let n = items
            .len()
            .checked_add(1)
            .ok_or_else(|| error(span, "scan allocation exceeds addressable size"))?;
        let mut out = TrackedVec::try_with_capacity(n).map_err(|why| error(span, why))?;
        out.try_push(acc.clone()).map_err(|why| error(span, why))?;
        out
    } else {
        TrackedVec::new()
    };
    for item in items {
        // A curried callback may retain the first application's frame in
        // its intermediate closure. Scope both stages together. For scan,
        // a frame-free sequence result also proves its accumulator is safe.
        acc = eval.checked_frame_scope(ty, |eval| {
            let part = eval.apply(f.clone(), vec![acc], span)?;
            eval.apply(part, vec![item.clone()], span)
        })?;
        if scan {
            prefix
                .try_push(acc.clone())
                .map_err(|why| error(span, why))?;
        }
    }
    Ok(if scan {
        V::Sequence(SharedValues::from_tracked(prefix))
    } else {
        acc
    })
}

fn concat(args: &[V], span: Span) -> R<V> {
    let left = collection(args[0].clone(), span)?;
    let a = left.schema().cloned();
    let right = collection(args[1].clone(), span)?;
    let b = right.schema().cloned();
    if a != b {
        return Err(error(
            span,
            "concatenation requires matching collection kinds and table schemas",
        ));
    }
    let len = left
        .len()
        .checked_add(right.len())
        .ok_or_else(|| error(span, "concatenation allocation exceeds addressable size"))?;
    Ok(wrap_shared(
        SharedValues::try_collect(
            len,
            span,
            left.iter_tracked(span).chain(right.iter_tracked(span)),
        )?,
        a,
    ))
}

fn pair(a: V, b: V, span: Span) -> R<V> {
    SharedValues::try_collect(2, span, [Ok(a), Ok(b)]).map(V::Tuple)
}

fn combinations(op: CoreOp, args: &[V], schema: Option<&Rc<TableSchema>>, span: Span) -> R<V> {
    let left = collection(args[0].clone(), span)?;
    let a = left.schema().cloned();
    let right = collection(args[1].clone(), span)?;
    let b = right.schema().cloned();
    if op == CoreOp::Zip {
        if a.is_some() || b.is_some() {
            return Err(error(span, "zip requires two sequences"));
        }
        if left.len() != right.len() {
            return Err(error(span, "zip requires equal lengths"));
        }
        return SharedValues::try_collect(
            left.len(),
            span,
            left.iter().zip(right.iter()).map(|(x, y)| pair(x, y, span)),
        )
        .map(V::Sequence);
    }
    let output_schema = match (a, b) {
        (None, None) => None,
        (Some(_), Some(_)) => Some(layout(schema, span)?),
        _ => return Err(error(span, "incompatible collection kinds")),
    };
    let count = left.len().saturating_mul(right.len());
    if count > resources::limits().max_elements {
        return Err(error(span, "prototype cross-product limit exceeded"));
    }
    let mut out = TrackedVec::try_with_capacity(count).map_err(|why| error(span, why))?;
    for left in left.iter_tracked(span) {
        let left = left?;
        for right in right.iter_tracked(span) {
            out.try_push(pair(left.clone(), right?, span)?)
                .map_err(|why| error(span, why))?;
        }
    }
    Ok(wrap_shared(SharedValues::from_tracked(out), output_schema))
}

fn sequence_product(eval: &mut Eval<'_>, input: &V, cartesian: bool, span: Span) -> R<V> {
    let V::Tuple(inputs) = input else {
        return Err(invariant(
            span,
            "checked sequence product needs tuple operands",
        ));
    };
    let width = inputs.len();
    if !crate::core::comprehensio::PRODUCT_WIDTH.contains(&width) {
        return Err(invariant(span, "checked sequence product width is invalid"));
    }
    let mut sources: [&[V]; 64] = [&[]; 64];
    for (target, input) in sources.iter_mut().zip(inputs.iter()) {
        *target = as_seq(input)
            .map_err(|_| invariant(span, "checked sequence product operand is not a sequence"))?;
    }
    let sources = &sources[..width];
    let count = if !cartesian {
        let len = sources[0].len();
        if sources.iter().any(|source| source.len() != len) {
            return Err(error(span, "counted zip requires equal lengths"));
        }
        len
    } else if sources.iter().any(|source| source.is_empty()) {
        0
    } else {
        sources
            .iter()
            .try_fold(1usize, |total, source| total.checked_mul(source.len()))
            .ok_or_else(|| {
                error(
                    span,
                    "counted Cartesian product cardinality exceeds addressable size",
                )
            })?
    };
    if count > resources::limits().max_elements {
        return Err(error(
            span,
            "counted sequence product exceeds element limit",
        ));
    }
    let slots = count.checked_mul(width).ok_or_else(|| {
        error(
            span,
            "counted sequence product work exceeds addressable size",
        )
    })?;
    eval.charge_work(slots, span)?;
    let output = SharedValues::try_collect(
        count,
        span,
        (0..count).map(|mut ordinal| {
            eval.charge_work(0, span)?;
            let mut indices = [0; 64];
            if cartesian {
                for (index, source) in indices.iter_mut().zip(sources).rev() {
                    *index = ordinal % source.len();
                    ordinal /= source.len();
                }
            } else {
                indices[..width].fill(ordinal);
            }
            SharedValues::try_collect(
                width,
                span,
                sources
                    .iter()
                    .zip(indices)
                    .map(|(source, index)| Ok(source[index].clone())),
            )
            .map(V::Tuple)
        }),
    )?;
    Ok(V::Sequence(output))
}

fn comprehension_entries(eval: &mut Eval<'_>, input: &V, span: Span) -> R<V> {
    match input {
        V::Sequence(_) | V::Table(_) => Ok(input.clone()),
        V::Dict(entries) => {
            if entries.len() > resources::limits().max_elements {
                return Err(error(
                    span,
                    "dictionary entry generator exceeds element limit",
                ));
            }
            entries.track().map_err(|reason| error(span, reason))?;
            eval.charge_work(entries.len().saturating_mul(2), span)?;
            SharedValues::try_collect(
                entries.len(),
                span,
                entries.iter().map(|(key, value)| {
                    eval.charge_work(0, span)?;
                    pair(key.clone(), value.clone(), span)
                }),
            )
            .map(V::Sequence)
        }
        _ => Err(invariant(span, "checked entry generator source is invalid")),
    }
}

fn distinct(v: &V, span: Span) -> R<V> {
    let xs = as_seq(v).map_err(|e| error(span, e))?;
    if xs.len() > DISTINCT_LIMIT {
        return Err(error(
            span,
            "prototype distinct limit (8192 items) exceeded",
        ));
    }
    let mut out = TrackedVec::new();
    // Text keys hash immutable bytes; their allocation leases are not key data.
    #[allow(clippy::mutable_key_type)]
    let mut scalars = HashSet::new();
    for entry in xs {
        // The scalar hash uses exactly equal's scalar equivalences (including
        // numeric kinds and signed real zero). Composite equality falls back
        // to ordered structural comparisons.
        let novel = if let Some(key) = key_metered(entry).map_err(|why| error(span, why))? {
            scalars.insert(key)
        } else {
            let mut unseen = true;
            for old in out.iter() {
                resources::charge_native_work(1).map_err(|why| error(span, why))?;
                if equal_metered(old, entry).map_err(|why| error(span, why))? {
                    unseen = false;
                    break;
                }
            }
            unseen
        };
        if novel {
            out.try_push(entry.clone())
                .map_err(|why| error(span, why))?;
        }
    }
    Ok(V::Sequence(SharedValues::from_tracked(out)))
}

fn lookup(args: &[V], span: Span) -> R<V> {
    let key = &args[0];
    let found = match &args[1] {
        V::Dict(xs) => find_key(xs, key).map_err(|why| error(span, why))?.cloned(),
        v => {
            let xs = collection(v.clone(), span)?;
            if let Some(i) = index(key, span)?.checked_sub(1) {
                xs.get_tracked(i, span)?
            } else {
                None
            }
        }
    };
    Ok(found.map_or(V::Optional(None), some))
}

fn window(op: CoreOp, args: &[V], span: Span) -> R<V> {
    use CoreOp::*;
    let first = index(&args[0], span)?;
    let (count, input) = if op == Slice {
        (index(&args[1], span)?, &args[2])
    } else {
        (0, &args[1])
    };
    let limits = |n: usize| -> R<(usize, usize)> {
        Ok(match op {
            Take => (0, first.min(n)),
            Drop => (first.min(n), n),
            Slice => {
                let start = first
                    .checked_sub(1)
                    .ok_or_else(|| error(span, "slice start is one-based"))?
                    .min(n);
                (start, start.saturating_add(count).min(n))
            }
            _ => return Err(invariant(span, "invalid collection-window operation")),
        })
    };
    if let V::String(s) = input {
        // Preserve the pre-existing one-based slice diagnostic before work.
        if op == Slice && first == 0 {
            return Err(error(span, "slice start is one-based"));
        }
        // Character counting and boundary discovery are separate scans.
        let units = resources::byte_work(s.len()).saturating_mul(3);
        resources::charge_native_work(units).map_err(|why| error(span, why))?;
        let (a, b) = limits(s.chars().count())?;
        let byte = |i| s.char_indices().nth(i).map_or(s.len(), |(pos, _)| pos);
        return crate::hir_eval::value::Text::copy(&s[byte(a)..byte(b)])
            .map(V::String)
            .map_err(|why| error(span, why));
    }
    if let V::Table(table) = input {
        let (start, end) = limits(table.len())?;
        return Ok(table.sliced(start, end));
    }
    let rows = collection(input.clone(), span)?;
    let (a, b) = limits(rows.len())?;
    SharedValues::try_collect(b - a, span, rows.iter_tracked(span).skip(a).take(b - a))
        .map(V::Sequence)
}

fn reverse(v: &V, span: Span) -> R<V> {
    if let V::String(s) = v {
        resources::charge_native_work(resources::byte_work(s.len()))
            .map_err(|why| error(span, why))?;
        return crate::hir_eval::value::Text::build(s.len(), |out| out.extend(s.chars().rev()))
            .map(V::String)
            .map_err(|why| error(span, why));
    }
    if let V::Table(table) = v {
        return Ok(table.reversed());
    }
    let items = collection(v.clone(), span)?;
    SharedValues::try_collect(items.len(), span, items.iter_tracked(span).rev()).map(V::Sequence)
}

fn matrix(op: CoreOp, v: &V, span: Span) -> R<V> {
    let xs = as_seq(v).map_err(|e| error(span, e))?;
    if op == CoreOp::Flatten {
        let mut out = TrackedVec::new();
        for row in xs {
            for cell in as_seq(row).map_err(|e| error(span, e))? {
                out.try_push(cell.clone()).map_err(|why| error(span, why))?;
            }
        }
        return Ok(V::Sequence(SharedValues::from_tracked(out)));
    }
    let rows = xs
        .iter()
        .map(as_seq)
        .collect::<NumericResult<Vec<_>>>()
        .map_err(|e| error(span, e))?;
    let cols = rows.first().map_or(0, |r| r.len());
    if rows.iter().any(|r| r.len() != cols) {
        return Err(error(span, "transpose requires a rectangular sequence"));
    }
    SharedValues::try_collect(
        cols,
        span,
        (0..cols).map(|column| {
            SharedValues::try_collect(
                rows.len(),
                span,
                rows.iter().map(|row| Ok(row[column].clone())),
            )
            .map(V::Sequence)
        }),
    )
    .map(V::Sequence)
}

fn extrema(op: CoreOp, v: &V, span: Span) -> R<V> {
    extrema_iter(op, as_seq(v).map_err(|e| error(span, e))?.iter(), span)
}

pub(super) fn extrema_iter<'a>(
    op: CoreOp,
    mut items: impl Iterator<Item = &'a V>,
    span: Span,
) -> R<V> {
    let Some(mut best) = items.next() else {
        return Ok(V::Optional(None));
    };
    for item in items {
        let c = order(best, item).map_err(|e| error(span, e))?;
        if if op == CoreOp::Max {
            c.is_lt()
        } else {
            c.is_gt()
        } {
            best = item;
        }
    }
    Ok(some(best.clone()))
}

fn bool_reduce(op: CoreOp, v: &V, span: Span) -> R<V> {
    bool_reduce_iter(op, as_seq(v).map_err(|e| error(span, e))?, span)
}

pub(super) fn bool_reduce_iter<'a>(
    op: CoreOp,
    items: impl IntoIterator<Item = &'a V>,
    span: Span,
) -> R<V> {
    let all = op == CoreOp::All;
    let mut result = all;
    for value in items {
        let value = as_bool(value).map_err(|e| error(span, e))?;
        result = if all {
            result && value
        } else {
            result || value
        };
    }
    Ok(V::Bool(result))
}

fn variance(v: &V) -> NumericResult<V> {
    use CoreOp::*;
    let seq = as_seq(v)?;
    if seq.is_empty() {
        return Ok(V::Optional(None));
    }
    let count = exact(seq.len() as i128);
    let mut sum = exact(0);
    for v in seq {
        sum = exact_binary(Add, &sum, v, Domain::Rational)?;
    }
    let mean = exact_binary(Div, &sum, &count, Domain::Rational)?;
    let mut squares = exact(0);
    for v in seq {
        let t = exact_binary(Sub, v, &mean, Domain::Rational)?;
        let square = exact_binary(Mul, &t, &t, Domain::Rational)?;
        squares = exact_binary(Add, &squares, &square, Domain::Rational)?;
    }
    Ok(some(exact_binary(Div, &squares, &count, Domain::Rational)?))
}

fn percentile(p: &V, v: &V) -> NumericResult<V> {
    use CoreOp::*;
    let zero = exact(0);
    let hundred = exact(100);
    if order(p, &zero)?.is_lt() || order(p, &hundred)?.is_gt() {
        return Err("percentile must be between 0 and 100");
    }
    let mut xs = as_seq(v)?.iter().collect::<Vec<_>>();
    if xs.is_empty() {
        return Ok(V::Optional(None));
    }
    let mut failure = None;
    xs.sort_by(|a, b| match order(a, b) {
        Ok(comparison) => comparison,
        Err(err) => {
            failure = Some(err);
            std::cmp::Ordering::Equal
        }
    });
    if let Some(err) = failure {
        return Err(err);
    }
    let h = exact_binary(Mul, p, &exact((xs.len() - 1) as i128), Domain::Rational)?;
    let h = exact_binary(Div, &h, &hundred, Domain::Rational)?;
    let (n, d) = as_ratio(&h)?;
    let (i, remainder) = n.div_rem(&d);
    debug_assert!(!i.is_negative() && !remainder.is_negative());
    let i = i.to_usize().ok_or("percentile index out of range")?;
    let x = xs[i];
    let result = if remainder.is_zero() {
        // Promote to the statically inferred q result even when the item is n/z/d.
        exact_binary(Add, x, &zero, Domain::Rational)?
    } else {
        let delta = exact_binary(Sub, xs[i + 1], x, Domain::Rational)?;
        let weight = rational(remainder, d)?;
        let increment = exact_binary(Mul, &delta, &weight, Domain::Rational)?;
        exact_binary(Add, x, &increment, Domain::Rational)?
    };
    Ok(some(result))
}

pub(super) fn apply(
    op: CoreOp,
    args: &[V],
    ty: &Type,
    schema: Option<&Rc<TableSchema>>,
    eval: &mut Eval<'_>,
    span: Span,
) -> Option<R<V>> {
    use CoreOp::*;
    Some(match op {
        Fold | Scan => fold_scan(eval, args, ty, op == Scan, span),
        Concat => concat(args, span),
        Distinct => distinct(&args[0], span),
        Lookup => lookup(args, span),
        Zip | Cartesian => combinations(op, args, schema, span),
        SequenceZipProduct | SequenceCartesianProduct => {
            sequence_product(eval, &args[0], op == SequenceCartesianProduct, span)
        }
        ComprehensionEntries => comprehension_entries(eval, &args[0], span),
        Take | Drop | Slice => window(op, args, span),
        Reverse => reverse(&args[0], span),
        Flatten | Transpose => matrix(op, &args[0], span),
        Variance => variance(&args[0]).map_err(|e| error(span, e)),
        Percentile => percentile(&args[0], &args[1]).map_err(|e| error(span, e)),
        Max | Min => extrema(op, &args[0], span),
        All | Any => bool_reduce(op, &args[0], span),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_eval::{repr, wrap, Exact, Table};
    use crate::types::Prim;

    fn nums(xs: &[i128]) -> V {
        wrap(
            xs.iter()
                .map(|&n| V::Exact(Exact::integer(n, Domain::Integer)))
                .collect(),
            None,
        )
    }

    #[test]
    fn extrema_and_stable_distinct() {
        let span = Span::at(0);
        let values = nums(&[3, 1, 3, 2]);
        assert_eq!(
            repr(&extrema(CoreOp::Min, &values, span).ok().unwrap()),
            "?1 1"
        );
        assert_eq!(
            repr(&extrema(CoreOp::Max, &values, span).ok().unwrap()),
            "?1 3"
        );
        assert_eq!(repr(&distinct(&values, span).ok().unwrap()), "[3 1 2]");
    }

    #[test]
    fn empty_cartesian_preserves_checked_output_schema() {
        let span = Span::at(0);
        let shape = Rc::new(TableSchema::Positional(vec![Type::Prim(Prim::Z)]));
        let layout = Rc::new(TableSchema::Positional(vec![
            Type::Tuple(vec![Type::Prim(Prim::Z)]),
            Type::Tuple(vec![Type::Prim(Prim::Z)]),
        ]));
        let input = Table::from_rows([].into(), shape);
        let result = combinations(
            CoreOp::Cartesian,
            &[input.clone(), input],
            Some(&layout),
            span,
        );
        assert!(
            matches!(result, Ok(V::Table(t)) if t.len() == 0 && Rc::ptr_eq(t.schema(), &layout))
        );
    }

    #[test]
    fn enclosing_exact_statistics_are_deterministic() {
        let values = nums(&[0, 5, 10]);
        assert_eq!(repr(&variance(&values).unwrap()), "?1 50/3");
        assert_eq!(repr(&percentile(&exact(25), &values).unwrap()), "?1 5/2",);
    }
}
