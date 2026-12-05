//! Admission of structural row operations. A function with the same type as
//! a projection is not evidence that its source contains an updatable field.
use super::{
    invalid, operations::relational_same as same, CoreOp, Error, ExprId, ExprKind, HirProgram,
    Span, Target, Type,
};
use crate::types::Row;

fn selector<'a>(p: &'a HirProgram, ids: Option<&[ExprId]>) -> Option<&'a str> {
    let id = ids?.first()?;
    let ExprKind::Reference(Target::Projection(label)) = &p.arena.get(id.0)?.kind else {
        return None;
    };
    (label.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
    .then_some(label)
}

pub(in crate::compiler::hir) fn signature(
    p: &HirProgram,
    op: CoreOp,
    xs: &[&Type],
    out: &Type,
    operands: Option<&[ExprId]>,
    at: Span,
) -> Result<(), Error> {
    use CoreOp::*;
    if matches!(op, RecPath | RecDrop) && selector(p, operands).is_none() {
        return Err(invalid(
            at,
            "HIR record operation requires a named projection witness",
        ));
    }
    if *out == Type::Never && xs.contains(&&Type::Never) {
        return Ok(());
    }
    let field_ty = |src: &Type, name: &str| {
        let row = match src {
            Type::Record(r) => r.clone(),
            _ => p.nominal_row(src)?,
        };
        row.fields
            .into_iter()
            .find_map(|(k, v)| (k == name).then_some(v))
    };
    let opt = |value: &Type, inner: &Type| matches!(value,Type::Optional(t) if same(t,inner));
    let valid = (|| {
        Some(match (op, xs) {
            (RecPath, [Type::Fun(src, target)]) => {
                let (root, focus) = out.lens_parts()?;
                same(root, src)
                    && same(focus, target)
                    && same(&field_ty(src, selector(p, operands)?)?, target)
            }
            (RecDrop, [Type::Fun(src, target), row @ Type::Record(r)]) => {
                let mut r = r.clone();
                let pos = r
                    .fields
                    .iter()
                    .position(|(k, _)| Some(k.as_str()) == selector(p, operands))?;
                let (_, t) = r.fields.remove(pos);
                same(src, row) && same(target, &t) && same(&Type::Record(r), out)
            }
            (RecMerge, [Type::Record(a), Type::Record(b)]) => {
                if a.tail.is_some() && (b.tail.is_some() || !b.fields.is_empty()) {
                    return None;
                }
                let fields: Vec<_> = a.fields.iter().chain(&b.fields).cloned().collect();
                let mut unique = std::collections::HashSet::new();
                if fields.iter().any(|(n, _)| !unique.insert(n)) {
                    return None;
                }
                same(
                    &Type::Record(Row {
                        fields,
                        tail: a.tail.or(b.tail),
                    }),
                    out,
                )
            }
            (RecThen, [outer, inner]) => {
                let (src, mid) = outer.lens_parts()?;
                let (mid2, dst) = inner.lens_parts()?;
                let (root, focus) = out.lens_parts()?;
                same(src, root) && same(mid, mid2) && same(dst, focus)
            }
            (RecGet | RecPreview, [path, input]) => {
                let (s, a) = path.lens_parts()?;
                if op == RecGet {
                    same(input, s) && same(out, a)
                } else {
                    opt(input, s) && opt(out, a)
                }
            }
            (RecSet | RecOver | RecOverSome, [path, update, input]) => {
                let (s, a) = path.lens_parts()?;
                let writes = if op == RecSet {
                    same(update, a)
                } else {
                    matches!(update,Type::Fun(x,y) if same(x,a)&&same(y,a))
                };
                writes
                    && same(input, out)
                    && if op == RecOverSome {
                        opt(out, s)
                    } else {
                        same(out, s)
                    }
            }
            _ => false,
        })
    })() == Some(true);
    valid.then_some(()).ok_or_else(|| {
        invalid(
            at,
            "HIR record operation disagrees with its checked row or lens signature",
        )
    })
}
