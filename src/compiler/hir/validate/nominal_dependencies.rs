//! Typed installation dependencies for source contextual witnesses.
//!
//! Lexical SCCs already order root value initializers, but do not contain
//! type-directed witness edges. Independently derive which root callable
//! shells must be available before any initializer runs. Never add a value
//! initializer to this plan or change the lexical groups.
use super::{invalid, CoreOp, Error, ExprKind, HirProgram, Span, SymbolId, Target};
use crate::{hir::program::EarlyCallables, resolve::strongly_connected_components};
use std::collections::{BTreeSet, HashMap};

enum Dependency {
    Lexical(SymbolId),
    Concrete(SymbolId),
    AbstractMap,
}

fn dependency(kind: &ExprKind) -> Option<Dependency> {
    use Dependency::*;
    let target = match kind {
        ExprKind::Load(id) => return Some(Lexical(*id)),
        ExprKind::Call(target, _) | ExprKind::Reference(target) => target,
        _ => return None,
    };
    match target {
        Target::Symbol(id) => Some(Lexical(*id)),
        Target::NominalMap(id) => Some(Concrete(*id)),
        // Today Map is the only abstract operation that can select a
        // source-defined witness. Its exact owner is fixed by the lexical
        // constructor evidence at instantiation, not by the runtime value.
        Target::Contextual(CoreOp::Map, _) => Some(AbstractMap),
        _ => None,
    }
}

pub(super) fn plan(
    p: &HirProgram,
    begins: &[usize],
    methods: impl IntoIterator<Item = SymbolId>,
) -> Result<Option<EarlyCallables>, Error> {
    let mut methods = methods.into_iter().peekable();
    if methods.peek().is_none() {
        return Ok(None);
    }
    let defs = p
        .groups
        .iter()
        .enumerate()
        .flat_map(|(group, ds)| {
            ds.iter()
                .enumerate()
                .map(move |(slot, d)| ((group, slot), d))
        })
        .collect::<Vec<_>>();
    let roots = defs
        .iter()
        .enumerate()
        .map(|(index, (_, def))| (def.symbol, index))
        .collect::<HashMap<_, _>>();
    // One shared abstract vertex avoids duplicating all candidate edges for
    // each generic map. It conservatively includes every registered method
    // a checked constructor witness can select.
    let abstract_map = defs.len();
    let mut edges = vec![BTreeSet::new(); defs.len() + 1];
    let mut visited = vec![false; defs.len()];
    let mut pending = Vec::new();
    for method in methods {
        let index = roots.get(&method).copied().ok_or_else(|| {
            invalid(
                Span::default(),
                "nominal contextual method has no root callable",
            )
        })?;
        edges[abstract_map].insert(index);
        if !std::mem::replace(&mut visited[index], true) {
            pending.push(index);
        }
    }
    pending.sort_unstable();
    let mut next = 0;
    while let Some(&index) = pending.get(next) {
        next += 1;
        let (_, def) = defs[index];
        if def.formals.is_empty() {
            return Err(invalid(
                def.span,
                "nominal contextual method needs a root callable",
            ));
        }
        // The independently checked arena has a contiguous post-order
        // subtree for each root. Include nested closures and suspended
        // bodies conservatively: their values can escape through callbacks.
        for node in &p.arena[begins[def.body.0]..=def.body.0] {
            let dependency = match dependency(&node.kind) {
                Some(Dependency::Lexical(id)) => roots.get(&id).copied(),
                Some(Dependency::Concrete(id)) => {
                    Some(roots.get(&id).copied().ok_or_else(|| {
                        invalid(node.span, "nominal contextual target has no root callable")
                    })?)
                }
                Some(Dependency::AbstractMap) => {
                    edges[index].insert(abstract_map);
                    continue;
                }
                None => None,
            };
            let Some(target) = dependency else {
                continue;
            };
            if defs[target].1.formals.is_empty() {
                return Err(invalid(
                    node.span,
                    "nominal contextual method cannot capture another root binding that is an eager value",
                ));
            }
            edges[index].insert(target);
            if !std::mem::replace(&mut visited[target], true) {
                pending.push(target);
            }
        }
    }

    // Callable-only cycles are safe; no body executes to install a shell.
    // Use the same iterative graph order as lexical declaration resolution.
    let positions = strongly_connected_components(&edges)
        .into_iter()
        .flatten()
        .filter(|&i| i < defs.len() && visited[i])
        .map(|i| defs[i].0)
        .collect();
    let symbols = pending.into_iter().map(|i| defs[i].1.symbol).collect();
    Ok(Some(EarlyCallables { positions, symbols }))
}
