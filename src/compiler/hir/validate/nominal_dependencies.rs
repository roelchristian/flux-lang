//! Typed installation dependencies for source contextual witnesses.
//!
//! Lexical SCCs already order root value initializers, but do not contain
//! type-directed witness edges. Independently derive which root callable
//! shells must be available before any initializer runs. Never add a value
//! initializer to this plan or change the lexical groups.
use super::{invalid, CoreOp, Error, ExprKind, HirProgram, Span, SymbolId, Target, Type};
use crate::core::operation::{ContextForm, ContextMethod};
use crate::hir::ExprNode;
use crate::{hir::program::EarlyCallables, resolve::strongly_connected_components};
use std::collections::{BTreeMap, BTreeSet, HashMap};

enum Dependency {
    Lexical(SymbolId),
    Concrete(SymbolId),
    Abstract(ContextMethod),
}

fn dependency(p: &HirProgram, node: &ExprNode) -> Option<Dependency> {
    use Dependency::*;
    let target = match &node.kind {
        ExprKind::Load(id) => return Some(Lexical(*id)),
        ExprKind::Call(target, _) | ExprKind::Reference(target) => target,
        _ => return None,
    };
    let structural = match target {
        Target::Builtin(CoreOp::Fold) => Some((ContextMethod::Fold, 3)),
        Target::Builtin(op) | Target::Contextual(op, _) | Target::OrderedContext(op, _) => {
            ContextForm::alias(*op)
                .or_else(|| op.context_signature().map(|sig| sig.form))
                .filter(|form| form.collects())
                .map(|form| {
                    (
                        ContextMethod::Traverse,
                        if form == ContextForm::Collect { 1 } else { 2 },
                    )
                })
        }
        _ => None,
    };
    if let Some((role, arity)) = structural {
        let source = match &node.kind {
            ExprKind::Call(_, operands) => &p.node(*operands.last()?).ty,
            ExprKind::Reference(_) => {
                let mut signature = &node.ty;
                for _ in 0..arity - 1 {
                    let Type::Fun(_, tail) = signature else {
                        return None;
                    };
                    signature = tail;
                }
                let Type::Fun(source, _) = signature else {
                    return None;
                };
                source
            }
            _ => return None,
        };
        return match source {
            Type::ApplyCtor(..) => Some(Abstract(role)),
            source => source.nominal_parts().and_then(|(owner, _)| {
                p.contextual_methods
                    .get(&(owner.clone(), role))
                    .copied()
                    .map(Concrete)
            }),
        };
    }
    match target {
        Target::Symbol(id) => Some(Lexical(*id)),
        Target::NominalContext(_, id) => Some(Concrete(*id)),
        // Source traversal dependencies were handled above under their distinct evidence role.
        Target::Contextual(op, _) => ContextForm::evidence_form(*op)
            .and_then(ContextMethod::from_form)
            .map(Abstract),
        _ => None,
    }
}

pub(super) fn plan(p: &HirProgram, begins: &[usize]) -> Result<Option<EarlyCallables>, Error> {
    if p.contextual_methods.is_empty() {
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
    // A shared abstract vertex per role avoids duplicating candidate edges
    // for every use of a generic method.
    let roles: BTreeSet<_> = p.contextual_methods.keys().map(|(_, role)| *role).collect();
    let vertices: BTreeMap<_, _> = roles
        .into_iter()
        .enumerate()
        .map(|(i, role)| (role, defs.len() + i))
        .collect();
    let mut edges = vec![BTreeSet::new(); defs.len() + vertices.len()];
    let mut visited = vec![false; defs.len()];
    let mut pending = Vec::new();
    for ((_, role), method) in &p.contextual_methods {
        let index = roots.get(method).copied().ok_or_else(|| {
            invalid(
                Span::default(),
                "nominal contextual method has no root callable",
            )
        })?;
        edges[vertices[role]].insert(index);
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
            let dependency = match dependency(p, node) {
                Some(Dependency::Lexical(id)) => roots.get(&id).copied(),
                Some(Dependency::Concrete(id)) => {
                    Some(roots.get(&id).copied().ok_or_else(|| {
                        invalid(node.span, "nominal contextual target has no root callable")
                    })?)
                }
                Some(Dependency::Abstract(role)) => {
                    if let Some(vertex) = vertices.get(&role) {
                        edges[index].insert(*vertex);
                    }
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
