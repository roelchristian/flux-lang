//! An ordinary startup image may schedule authored callbacks only when every
//! checked callable is present. Publication remains a separate startup proof;
//! this image has neither an action root nor permission to force suspensions.
use super::*;

pub(in super::super) fn complete_startup(ir: ExecutionIr<'_>) -> Option<ExecutableModule> {
    let source = ir.program();
    if source.arena.len() > MAX_NODES
        || source.groups.len() > MAX_NODES
        || !source
            .groups
            .iter()
            .flatten()
            .any(|def| def.formals.is_empty())
    {
        return None;
    }
    let mut lower = Lower::new(source, true);
    lower.image.complete_callables = true;
    lower.evidence_scopes = Some(evidence_scope::EvidenceScopes::derive(
        source,
        &lower.captura,
    )?);
    // The numeric recipe's checked sites take priority when they also fit
    // ordinary lowering. This retains the existing packed range handoff.
    lower.image.startup_claim = startup::DataStartup::derive(ir).map_or(
        startup::StartupClaim::Ordinary,
        startup::StartupClaim::ClosedData,
    );
    lower.call_evidence = call_evidence::CallEvidence::admit(source, false, true)?;
    for (group, definitions) in source.groups.iter().enumerate() {
        for (slot, definition) in definitions.iter().enumerate() {
            let (group, slot) = (group as u32, slot as u32);
            if definition.formals.is_empty() {
                lower.add_initializer(Origin::Initializer { group, slot }, definition)?;
            } else {
                let before = lower.decls.len();
                lower.add_definition(Origin::Named { group, slot }, definition);
                if lower.decls.len() != before + 1
                    || !lower.call_evidence.covers_contract(definition, true)
                {
                    return None;
                }
            }
        }
    }
    for (index, node) in source.arena.iter().enumerate() {
        let scope = ExprId(index);
        if let ExprKind::Closure { formals, body } = &node.kind {
            let before = lower.decls.len();
            lower.add_island(Origin::Anonymous(scope), *body, None, formals, &node.ty);
            if lower.decls.len() != before + 1 {
                return None;
            }
        }
        if let ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } = &node.kind {
            for (step, item) in steps.iter().enumerate() {
                if let Step::Define(definition) = item {
                    if definition.formals.is_empty() {
                        continue;
                    }
                    let before = lower.decls.len();
                    lower.add_definition(
                        Origin::Scoped {
                            scope,
                            step: step as u32,
                        },
                        definition,
                    );
                    if lower.decls.len() != before + 1
                        || !lower.call_evidence.covers_contract(definition, true)
                    {
                        return None;
                    }
                }
            }
        }
    }
    // All owners are emitted once. There is no pruning or partial-image
    // fallback under the complete invocation claim.
    let mut graph = seeded_graph::SeededGraph::new(lower.decls.len());
    for owner in 0..lower.decls.len() {
        let first_site = lower.image.sites.len();
        let function = lower.emit_body(owner)?;
        for site in &lower.image.sites[first_site..] {
            graph.observe(owner, site.callee);
        }
        lower.image.functions.push(function);
    }
    if graph.has_legacy_demand()
        || lower
            .image
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Instruction::Capture(Capture::Pure { .. })))
    {
        return None;
    }
    Some(lower.image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(source: &str) -> HirProgram {
        let syntax = crate::parser::parse(source).unwrap();
        crate::semantic::prepare(&syntax, crate::semantic::Mode::Script)
            .unwrap()
            .hir()
            .clone()
    }

    #[test]
    fn complete_startup_owns_callables_without_an_action_root() {
        for source in [
            "id(x:~a):~a := x\nvalues := @: &id [.{value := 1z} .{value := 2z}]\n",
            "capture(bias:z):z -> z := \\x -> + bias x\nvalues := @: (capture 7z) [1z 2z]\n",
            "add(a:z,b:z):z := + a b\nsaved := @ &add 7z\nvalues := @: saved [1z 2z]\n",
            "values := @: &-: [1z 2z]\n",
            "step(x:n):!n := ! =>\n    + x 1n\npending := @: &step [1n 2n]\n",
            include_str!("../../../../../tests/fixtures/consummatio/sort-eager.flx"),
        ] {
            let source = program(source);
            let ir = ExecutionIr::admit(&source).unwrap();
            let image = complete_startup(ir).expect("all source callable bodies must lower");
            verify::module(ir, &image).unwrap();
            assert!(image.complete_callables && image.generic_calls());
            assert!(!image.general_actions());
            assert!(image.entry.is_none());
            assert!(image.action_imports.is_empty());
            assert!(image
                .functions
                .iter()
                .all(|function| !matches!(function.origin, Origin::ActionBody { .. })));
            assert!(!image
                .code
                .iter()
                .any(|instruction| matches!(instruction.op, Instruction::Action(_))));
            assert!(VerifiedStartup::claim(ir, &image).unwrap().is_some());
        }
    }

    #[test]
    fn generalized_factory_requires_a_closure_return_and_lexical_numeric_evidence() {
        let source = program(include_str!(
            "../../../../../examples/mathematics/shape-frames.flx"
        ));
        let (definition, factory) = source
            .groups
            .iter()
            .flatten()
            .find_map(|definition| {
                Some((
                    definition,
                    scalar_evidence::closure_factory(&source, definition)?,
                ))
            })
            .unwrap();
        let ir = ExecutionIr::from_prepared(&source);
        let image = complete_startup(ir).expect("verified generalized closure factory");
        verify::module(ir, &image).unwrap();

        let mut forged = source.clone();
        forged.arena[factory.returned.0].kind = ExprKind::Load(definition.symbol);
        assert!(scalar_evidence::closure_factory(&forged, definition).is_none());

        let mut forged = source.clone();
        forged
            .groups
            .iter_mut()
            .flatten()
            .find(|def| def.symbol == definition.symbol)
            .unwrap()
            .scheme
            .constraints
            .clear();
        assert!(complete_startup(ExecutionIr::from_prepared(&forged)).is_none());
    }

    fn remove_last_owner(image: &mut ExecutableModule) {
        let owner = image.functions.pop().unwrap();
        image.code.truncate(owner.start.0 as usize);
        image.constants.truncate(
            image
                .code
                .iter()
                .filter(|instruction| matches!(instruction.op, Instruction::Constant { .. }))
                .count(),
        );
        image.sites.truncate(
            image
                .code
                .iter()
                .filter(|instruction| matches!(instruction.op, Instruction::Call { .. }))
                .count(),
        );
    }

    #[test]
    fn complete_callables_rejects_omitted_anonymous_body_and_same_count_substitution() {
        let source = program("one:z -> z := \\x -> + x 1z\ntwo:z -> z := \\x -> + x 2z\n");
        let ir = ExecutionIr::admit(&source).unwrap();
        let mut image = complete_startup(ir).unwrap();
        verify::module(ir, &image).unwrap();
        let last = image.functions.len() - 1;
        let original = image.functions[last].origin;
        image.functions[last].origin = image.functions[last - 1].origin;
        assert!(verify::module(ir, &image).is_err());
        image.functions[last].origin = original;
        remove_last_owner(&mut image);
        assert!(verify::module(ir, &image).is_err());
        // The old partial image can transport a closure without owning its
        // invocation. A completeness bit must not upgrade that transport.
        image.complete_callables = false;
        verify::module(ir, &image).unwrap();
        image.complete_callables = true;
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn complete_startup_requires_all_initializers_in_publication_order() {
        let source = program("id(x:z):z := x\none := id 1z\ntwo := id 2z\n");
        let ir = ExecutionIr::admit(&source).unwrap();
        let mut image = complete_startup(ir).unwrap();
        verify::module(ir, &image).unwrap();
        remove_last_owner(&mut image);
        assert!(verify::module(ir, &image).is_err());
        image.complete_callables = false;
        verify::module(ir, &image).unwrap();
        assert!(VerifiedStartup::claim(ir, &image).unwrap().is_none());
        image.complete_callables = true;
        assert!(verify::module(ir, &image).is_err());

        let mut image = complete_startup(ir).unwrap();
        let initializers: Vec<_> = image
            .functions
            .iter()
            .enumerate()
            .filter(|(_, owner)| matches!(owner.origin, Origin::Initializer { .. }))
            .map(|(id, _)| id)
            .collect();
        let first = image.functions[initializers[0]].origin;
        let second = image.functions[initializers[1]].origin;
        image.functions[initializers[0]].origin = second;
        image.functions[initializers[1]].origin = first;
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn incomplete_images_do_not_acquire_generic_demand_or_action_capability() {
        let source = program("id(x:z):z := x\nvalues := @: &id [1z 2z]\n! =>\n    0n\n");
        let ir = ExecutionIr::admit(&source).unwrap();
        let mut image = complete_startup(ir).unwrap();
        verify::module(ir, &image).unwrap();
        image.complete_callables = false;
        assert!(
            verify::module(ir, &image).is_err(),
            "Map needs independently complete coverage"
        );
        image.complete_callables = true;
        image.entry = Some(Entry::ClosedAction {
            scope: ir.program().entry.unwrap(),
            tail: FunctionId(0),
        });
        assert!(
            verify::module(ir, &image).is_err(),
            "invocation does not grant force or a root"
        );
    }

    #[test]
    fn complete_universe_rejects_a_legacy_bridge_for_an_owned_generic_terminal() {
        let source = program(
            "<< query\ndrain(plan:query[.{value:z}]):#.{value:z} := query.run plan\nsaved := 1z\n",
        );
        let ir = ExecutionIr::admit(&source).unwrap();
        let mut complete = complete_startup(ir).expect("general query terminal owns the callable");
        verify::module(ir, &complete).unwrap();
        let mut partial = islands(ir).expect("ordinary legacy islands remain available");
        verify::module(ir, &partial).unwrap();
        assert!(VerifiedStartup::claim(ir, &partial).unwrap().is_some());
        let legacy = partial
            .sites
            .iter()
            .find(|site| {
                matches!(
                    site.callee, Callee::Native(site) if site.operation == CoreOp::QueryMaterialize
                )
            })
            .unwrap()
            .callee;
        partial.complete_callables = true;
        assert!(verify::module(ir, &partial).is_err());
        let site = complete
            .sites
            .iter()
            .position(|site| {
                matches!(
                    site.callee, Callee::Query(site) if site.generic
                )
            })
            .expect("general terminal uses its independently verified query protocol");
        let original = complete.sites[site].callee;
        complete.sites[site].callee = legacy;
        assert!(verify::module(ir, &complete).is_err());
        complete.sites[site].callee = original;
        complete.complete_callables = false;
        assert!(verify::module(ir, &complete).is_err());
    }
}
