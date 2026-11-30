//! Deterministic graph decomposition and top-level cycle diagnostics.

use super::{decl_name, SymbolKind};
use crate::{diagnostic::Span, parser::Program, visible_symbol, Error};
use std::collections::BTreeSet;

/// Iterative Kosaraju over dense vertex indices. Edges point from dependents to
/// dependencies, so the result is dependency-first. Members of each component
/// are sorted by index; traversal uses index order to break ties consistently.
pub(crate) fn strongly_connected_components(edges: &[BTreeSet<usize>]) -> Vec<Vec<usize>> {
    let n = edges.len();
    let mut reverse = vec![Vec::new(); n];
    for (i, ds) in edges.iter().enumerate() {
        for &j in ds {
            reverse[j].push(i);
        }
    }
    let mut seen = vec![false; n];
    let mut postorder = Vec::with_capacity(n);
    let mut dfs = Vec::new();
    for i in 0..n {
        if seen[i] {
            continue;
        }
        seen[i] = true;
        dfs.push((i, edges[i].iter()));
        while let Some((j, children)) = dfs.last_mut() {
            if let Some(&k) = children.next() {
                if !seen[k] {
                    seen[k] = true;
                    dfs.push((k, edges[k].iter()));
                }
            } else {
                postorder.push(*j);
                dfs.pop();
            }
        }
    }
    drop(dfs);
    seen.fill(false);
    let mut components = Vec::new();
    let mut stack = Vec::new();
    for i in postorder.into_iter().rev() {
        if seen[i] {
            continue;
        }
        seen[i] = true;
        stack.push(i);
        let mut component = Vec::new();
        while let Some(j) = stack.pop() {
            component.push(j);
            for &k in &reverse[j] {
                if !seen[k] {
                    seen[k] = true;
                    stack.push(k);
                }
            }
        }
        component.sort_unstable();
        components.push(component);
    }
    components.reverse();
    components
}

pub(super) fn groups(edges: &[BTreeSet<usize>], p: &Program) -> Result<Vec<Vec<usize>>, Error> {
    let components = strongly_connected_components(edges);
    // Policy is separate from the graph walk. Diagnose cycles in the original
    // second-pass order, before returning the reversed dependency order.
    for component in components.iter().rev() {
        let first = component[0];
        if component.len() > 1 || edges[first].contains(&first) {
            if let Some(&v) = component
                .iter()
                .find(|&&j| !matches!(decl_name(&p.defs[j]), Some((_, SymbolKind::Callable(_), _))))
            {
                let names = component
                    .iter()
                    .filter_map(|&j| decl_name(&p.defs[j]).map(|(n, _, _)| n))
                    .collect::<Vec<_>>()
                    .join(", ");
                let start = p.defs[v].start();
                let end = decl_name(&p.defs[v]).map_or(start, |(name, _, _)| {
                    start.saturating_add(visible_symbol(name).len())
                });
                let mut error =
                    Error::new(start, format!("cyclic value dependency involving {names}"))
                        .with_excerpt(end);
                for j in component.iter().copied().filter(|j| *j != v).take(4) {
                    if let Some((name, _, start)) = decl_name(&p.defs[j]) {
                        error = error.with_note(
                            Span::at(start),
                            format!("`{}` also participates in the cycle", visible_symbol(name)),
                        );
                    }
                }
                return Err(error);
            }
        }
    }
    Ok(components)
}

#[cfg(test)]
mod tests {
    use super::strongly_connected_components;
    use std::collections::BTreeSet;

    #[test]
    fn components_are_dependency_first_with_stable_ties_and_member_order() {
        let edges = [&[2, 4][..], &[3], &[0, 3], &[], &[5], &[4], &[6], &[]]
            .map(|row| row.iter().copied().collect());
        assert_eq!(
            strongly_connected_components(&edges),
            [vec![3], vec![4, 5], vec![0, 2], vec![1], vec![6], vec![7]]
        );
    }

    #[test]
    fn independent_top_level_cycles_keep_existing_diagnostic_priority() {
        let source = "early := oldest; oldest := early; late := latest; latest := late;";
        let parsed = crate::parser::parse_historical(source).unwrap();
        let error = crate::resolve::resolve(&parsed).unwrap_err();
        assert_eq!(error.start, source.find("late :=").unwrap());
        assert_eq!(
            error.message,
            "cyclic value dependency involving late, latest"
        );
    }

    #[test]
    fn every_small_graph_matches_independent_mutual_reachability() {
        for n in 0..=3 {
            for mask in 0..(1usize << (n * n)) {
                let edges = (0..n)
                    .map(|i| {
                        (0..n)
                            .filter(|j| mask & (1 << (i * n + j)) != 0)
                            .collect::<BTreeSet<_>>()
                    })
                    .collect::<Vec<_>>();
                let mut reachable = vec![vec![false; n]; n];
                for (i, deps) in edges.iter().enumerate() {
                    reachable[i][i] = true;
                    for &j in deps {
                        reachable[i][j] = true;
                    }
                }
                for k in 0..n {
                    for i in 0..n {
                        for j in 0..n {
                            reachable[i][j] |= reachable[i][k] && reachable[k][j];
                        }
                    }
                }
                let mut groups = vec![None; n];
                for (position, component) in
                    strongly_connected_components(&edges).iter().enumerate()
                {
                    assert!(component.is_sorted());
                    for &member in component {
                        assert!(groups[member].replace(position).is_none());
                    }
                }
                assert!(groups.iter().all(Option::is_some));
                for (i, deps) in edges.iter().enumerate() {
                    for &j in deps {
                        assert!(groups[j] <= groups[i]);
                    }
                    for j in 0..n {
                        assert_eq!(groups[i] == groups[j], reachable[i][j] && reachable[j][i]);
                    }
                }
            }
        }
    }

    #[test]
    fn a_long_dependency_chain_needs_no_recursive_graph_walk() {
        const N: usize = 16_384;
        let edges = (0..N)
            .map(|i| ((i + 1)..N.min(i + 2)).collect())
            .collect::<Vec<_>>();
        let components = strongly_connected_components(&edges);
        assert_eq!(components.len(), N);
        assert!(components.iter().rev().enumerate().all(|(i, c)| c == &[i]));
    }
}
