//! Carry the checked stable permutation as a table view when a sort key is a
//! direct structural projection. Computed selectors stay on the ordered row
//! path: only the admitted projection has no user code to invoke.
use super::Eval;
use crate::{
    hir::{CoreOp, ExprId, ExprKind, Span, Target},
    hir_eval::{
        error, invariant, ordering, relational::grouping::key_slot, resources, sort_work, Table, R,
        V,
    },
    types::{Prim, Type},
};

pub(super) fn try_table(
    eval: &mut Eval<'_>,
    callback: &V,
    table: &Table,
    descending: bool,
    span: Span,
) -> Option<R<V>> {
    if !resources::optimized() || !eval.native_leaf_headroom() {
        return None;
    }
    let row_bytes = table.full_columnar_row_bytes()?;
    let slot = key_slot(callback, table)?;
    let len = table.len();
    // Decline before the first logical callback if the reference row path
    // could hit a tracked allocation limit here. Its peak includes the
    // retained rows, pairs, checked permutation scratch and output slots.
    let reference_ceiling = row_path_ceiling(row_bytes, len)?;
    if reference_ceiling > resources::available_memory() {
        return None;
    }
    let mut keys = resources::TrackedVec::try_with_capacity(len).ok()?;

    Some((|| {
        for row in 0..len {
            // A saturated native projection has exactly one application tick.
            // Native headroom admitted above is stricter than its bridge guard.
            eval.tick(span)?;
            let key = table
                .cell(row, slot)
                .ok_or_else(|| invariant(span, "missing checked sort column cell"))?;
            keys.try_push(key).map_err(|why| error(span, why))?;
        }
        let indices = ordering::permutation(&keys, |key| key, descending, eval, span)?;
        let (indices, memory) = indices.into_parts();
        table.gather(indices, memory, span)
    })())
}

fn row_path_ceiling(row_bytes: usize, len: usize) -> Option<usize> {
    len.checked_mul(
        row_bytes.checked_add(size_of::<(V, V)>() + 2 * size_of::<usize>() + size_of::<V>())?,
    )
}

#[derive(Clone, Copy)]
struct Layer<'a> {
    call: Span,
    callback: Span,
    field: &'a str,
    kind: Prim,
}

// Preflight is limited to a small chain of pure projections over an
// already initialized table. No expression needs to be run speculatively,
// and selector costs cannot depend on the intermediate row order.
pub(super) fn try_chain(eval: &mut Eval<'_>, root: ExprId, env: usize) -> Option<R<V>> {
    const MAX_KEYS: usize = 4;
    if !resources::optimized()
        || eval.controlled
        || !eval.native_leaf_headroom()
        || resources::limits().max_exact_bits < 128
    {
        return None;
    }
    let program = eval.p;
    let node = program.node(root);
    let ExprKind::Call(Target::Builtin(op @ (CoreOp::SortAsc | CoreOp::SortDesc)), _) = &node.kind
    else {
        return None;
    };
    if !matches!(node.ty, Type::Table(_)) {
        return None;
    }
    let mut layers = [None; MAX_KEYS];
    let mut width = 0;
    let mut next = root;
    while let ExprKind::Call(Target::Builtin(next_op), ids) = &program.node(next).kind {
        let [key, input] = ids.as_slice() else {
            return None;
        };
        if next_op != op || program.node(next).ty != node.ty || width == MAX_KEYS {
            return None;
        }
        let key = program.node(*key);
        let (ExprKind::Reference(Target::Projection(field)), Type::Fun(_, result)) =
            (&key.kind, &key.ty)
        else {
            return None;
        };
        let Type::Prim(kind @ (Prim::Z | Prim::N | Prim::R | Prim::C)) = result.as_ref() else {
            return None;
        };
        layers[width] = Some(Layer {
            call: program.node(next).span,
            callback: key.span,
            field,
            kind: *kind,
        });
        width += 1;
        next = *input;
    }
    if width < 2 || eval.depth.checked_add(width as u16)? > eval.max_depth {
        return None;
    }
    let source = program.node(next);
    let ExprKind::Load(binding) = source.kind else {
        return None;
    };
    let V::Table(table) = eval.ready_numeric(env, binding)?.clone() else {
        return None;
    };

    // The generic passes can reserve/output one backing per layer. Treat
    // that full sum as a conservative ceiling before attempting the kernel.
    let len = table.len();
    if len < 16
        || row_path_ceiling(table.full_columnar_row_bytes()?, len)?.checked_mul(width)?
            > resources::available_memory()
    {
        return None;
    }

    // Both paths debit the same stable logical allowance per key. Compact
    // numeric and scalar character keys require no metered admission work.
    let per_layer = sort_work(len, std::iter::empty())
        .ok()?
        .checked_add(len)?
        .checked_add(1)?;
    let expression_ticks = width.checked_mul(2)?; // excluding the entered root
    let work = per_layer
        .checked_mul(width)?
        .checked_add(expression_ticks)?;
    if work > eval.fuel.remaining() {
        return None;
    }

    let mut specs = [(0, Prim::Z); MAX_KEYS];
    for (spec, layer) in specs.iter_mut().zip(layers[..width].iter().flatten()) {
        *spec = (table.slot(layer.field)?, layer.kind);
    }
    let mut keys = resources::TrackedVec::try_with_capacity(len.checked_mul(width)?).ok()?;
    for row in 0..len {
        for &(slot, kind) in &specs[..width] {
            let value = table.cell(row, slot)?;
            keys.try_push(compact_key(value, kind)?).ok()?;
        }
    }
    let descending = *op == CoreOp::SortDesc;
    let indices = ordering::stable_permutation(
        len,
        || Ok(()),
        |a, b| {
            let cmp = keys[a * width..][..width].cmp(&keys[b * width..][..width]);
            Ok(if descending { cmp.reverse() } else { cmp })
        },
        node.span,
    )
    .ok()?;

    // No fallible selectors, guards, host polls, or unadmitted work were
    // skipped. Keep the evaluator's expression-entry ticks and depth
    // profile independent of native kernel choice.
    fn charge_entries(eval: &mut Eval<'_>, layers: &[Option<Layer<'_>>], source: Span) -> R<()> {
        let layer = layers[0].expect("checked sort layer");
        eval.with_expression(layer.callback, |_| Ok(()))?;
        if let Some(next) = layers.get(1).copied().flatten() {
            eval.with_expression(next.call, |eval| charge_entries(eval, &layers[1..], source))
        } else {
            eval.with_expression(source, |_| Ok(()))
        }
    }

    Some((|| {
        charge_entries(eval, &layers[..width], source.span)?;
        for layer in layers[..width].iter().flatten().rev() {
            eval.charge_work(per_layer, layer.call)?;
        }
        let (indices, memory) = indices.into_parts();
        table.gather(indices, memory, node.span)
    })())
}

fn compact_key(value: V, kind: Prim) -> Option<u128> {
    // Transform compact keys into monotone unsigned integers. This keeps the
    // common lexicographic comparator allocation-free and infallible.
    match (value, kind) {
        (V::Exact(n), Prim::Z | Prim::N) if n.d == 1 => Some((n.n as u128) ^ (1 << 127)),
        (V::Real(radix), Prim::R) if radix.is_finite() => {
            // Flux considers both signs of zero equal, including stability
            // when +/- zero appear in different rows of a descending sort.
            let bits = if radix == 0.0 { 0 } else { radix.to_bits() };
            let sign = 1 << 63;
            Some(u128::from(if bits & sign == 0 {
                bits ^ sign
            } else {
                !bits
            }))
        }
        (V::Char(value), Prim::C) => Some(u128::from(u32::from(value))),
        _ => None,
    }
}
