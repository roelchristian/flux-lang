//! Bounded capture plans from the admitted postorder ownership graph.
use super::{ExprId, ExprKind, HashMap, HirProgram, Step, SymbolId};
use std::rc::Rc;

use crate::hir::{program::PreciseCaptures, CaptureSite};

const MAX_FREE_LOCALS: usize = 16;
const MAX_LOCAL_USES: usize = 256;
const MAX_CAPTURE_SLOTS: usize = 262_144;

/// Includes free uses by nested code: an outer suspension may later create a
/// child closure that needs a binding that the outer body never reads itself.
/// Traversal is bounded independently of a subtree's full size; wider bodies
/// simply retain the existing linked environment.
pub(super) fn prepare(
    p: &HirProgram,
    begins: &[usize],
    uses: &[(SymbolId, usize)],
    local: &HashMap<SymbolId, (usize, usize, usize)>,
) {
    let sites = || {
        p.arena.iter().enumerate().flat_map(|(i, node)| {
            let expression = matches!(
                node.kind,
                ExprKind::Closure { .. }
                    | ExprKind::Block {
                        suspended: true,
                        ..
                    }
            )
            .then_some((CaptureSite::Expression(ExprId(i)), i, &[][..]));
            let definitions = match &node.kind {
                ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } => {
                    steps.as_slice()
                }
                _ => &[],
            };
            expression
                .into_iter()
                .chain(definitions.iter().filter_map(|step| match step {
                    Step::Define(def) if !def.formals.is_empty() => Some((
                        CaptureSite::CallableBody(def.body),
                        def.body.0,
                        def.formals.as_slice(),
                    )),
                    _ => None,
                }))
        })
    };
    if sites().next().is_none() {
        return;
    }
    let ordered_uses = uses
        .iter()
        .filter_map(|(symbol, at)| {
            local
                .get(symbol)
                .map(|&(_, _, introducer)| (*at, introducer, *symbol))
        })
        .collect::<Vec<_>>();
    debug_assert!(ordered_uses.windows(2).all(|w| w[0].0 <= w[1].0));
    let mut plans = PreciseCaptures::new();
    let mut budget = MAX_CAPTURE_SLOTS;
    for (site, i, formals) in sites() {
        let lo = ordered_uses.partition_point(|&(at, ..)| at < begins[i]);
        let hi = ordered_uses.partition_point(|&(at, ..)| at <= i);
        if hi - lo > MAX_LOCAL_USES {
            continue;
        }
        let mut free = [None; MAX_FREE_LOCALS];
        let mut width = 0;
        for &(_, introducer, symbol) in &ordered_uses[lo..hi] {
            if introducer > i
                && !formals.contains(&symbol)
                && !free[..width].contains(&Some(symbol))
            {
                if width == free.len() {
                    width += 1;
                    break;
                }
                free[width] = Some(symbol);
                width += 1;
            }
        }
        if width > free.len() || (width == 0 && matches!(site, CaptureSite::Expression(_))) {
            continue;
        }
        let Some(rest) = budget.checked_sub(width.max(1)) else {
            break;
        };
        budget = rest;
        let mut symbols = free[..width].iter().flatten().copied().collect::<Vec<_>>();
        symbols.sort_unstable();
        plans.insert(site, symbols.into_boxed_slice());
    }
    *p.precise_captures.borrow_mut() = (!plans.is_empty()).then(|| Rc::new(plans));
}
