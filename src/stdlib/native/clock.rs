//! Explicit observations of an injected host clock.
use super::super::{
    effects, error, exact_i128, invariant, Action, CoreOp, Domain, Eval, Span, R, V,
};
use crate::{
    hir_eval::{phase_detail::host_io, wide},
    host_fault::FileFault,
};
use std::{io, rc::Rc};

pub(super) fn construct(op: CoreOp, args: &[V], span: Span) -> R<V> {
    if !args.is_empty() {
        return Err(invariant(span, "invalid clock operands"));
    }
    Ok(V::Action(Rc::new(Action::Library(op, Vec::new()))))
}

pub(super) fn execute(op: CoreOp, args: &[V], eval: &mut Eval<'_>, span: Span) -> R<V> {
    if !args.is_empty() {
        return Err(invariant(span, "invalid suspended clock operands"));
    }
    let (domain, label) = match op {
        CoreOp::ClockNow => (Domain::Integer, "clock.now"),
        CoreOp::ClockMonotonic => (Domain::Natural, "clock.monotonic"),
        _ => return Err(invariant(span, "invalid clock operation")),
    };
    let effect = op
        .native_host_effect()
        .ok_or_else(|| invariant(span, "missing native host effect guard"))?;
    if let Some(denial) = eval.capabilities.denial(effect.guard, label) {
        return effects::on_io(eval.p, Err(denial), span);
    }
    let observation = if op == CoreOp::ClockNow {
        host_io(|| eval.input.wall_clock_ns())
    } else {
        host_io(|| eval.input.monotonic_clock_ns()).and_then(|ns| {
            if ns >= 0 {
                Ok(ns)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "negative monotonic tick",
                ))
            }
        })
    };
    let result = match observation {
        Ok(ns) => {
            let bits = u128::BITS - ns.unsigned_abs().leading_zeros();
            if u64::from(bits) > wide::max_bits() {
                return Err(error(span, wide::RESOURCE));
            }
            Ok(exact_i128(ns, domain))
        }
        Err(err) => match FileFault::system(label, err, false) {
            FileFault::Io(fault) => Err(fault),
            FileFault::Stop(stop) => return Err(error(span, stop.message())),
        },
    };
    effects::on_io(eval.p, result, span)
}
