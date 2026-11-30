//! Dispatch typed text, calendar and host operations to their native domains.
use super::{effects, error, Action, CoreOp, Eval, HirProgram, Span, R, V};
use crate::hir_eval::{resources::SharedValues, value::Text};
use std::rc::Rc;

mod calendar;
mod clock;
mod host;
mod regex;
mod text;
mod unicode;

pub(super) use text::concatenate;

const TEXT_LIMIT: usize = 8 * 1024 * 1024;

fn string(s: &str, span: Span) -> R<V> {
    Text::copy(s).map(V::String).map_err(|why| error(span, why))
}

fn optional(v: Option<V>) -> V {
    V::Optional(v.map(Rc::new))
}

fn sequence(n: usize, items: impl IntoIterator<Item = R<V>>, span: Span) -> R<V> {
    SharedValues::try_collect(n, span, items).map(V::Sequence)
}

fn typed_failure(
    program: &HirProgram,
    owner: &str,
    tag: &str,
    payload: &str,
    detail: impl Into<String>,
    span: Span,
) -> R<V> {
    Ok(effects::failure(
        effects::variant(program, owner, tag, vec![string(payload, span)?], span)?,
        span,
        Some(detail.into()),
    ))
}

pub(super) fn apply_core(op: CoreOp, args: &[V], span: Span, program: &HirProgram) -> Option<R<V>> {
    use CoreOp::*;
    Some(match op {
        ReadLine | FsList | FsMkdir | SysArgs | SysPid | SysEnv | FsBase | FsJoin => {
            host::construct(op, args, span)
        }
        StrUpper | StrLower | StrTrim | StrSplit | StrJoin => text::apply(op, args, span),
        StrGraphemes | StrGraphemeCount | StrNfc | StrNfd | StrNfkc | StrNfkd => {
            unicode::apply(op, args, span)
        }
        ClockNow | ClockMonotonic => clock::construct(op, args, span),
        RxFind => regex::apply(args, program, span),
        DtDays | DtDate => calendar::apply(op, args, program, span),
        _ => return None,
    })
}

pub(super) fn apply_action(action: &Action, eval: &mut Eval<'_>, span: Span) -> Option<R<V>> {
    let Action::Library(op, args) = action else {
        return None;
    };
    if matches!(op, CoreOp::ClockNow | CoreOp::ClockMonotonic) {
        return Some(clock::execute(*op, args, eval, span));
    }
    Some(host::execute(
        *op,
        args,
        eval.p,
        eval.stdin,
        eval.args,
        eval.capabilities,
        span,
    ))
}
