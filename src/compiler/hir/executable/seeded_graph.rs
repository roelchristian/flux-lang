//! Seeded continuations only own graphs that cannot call the reference
//! evaluator through a deferred native demand. Lowering supplies its
//! candidate edges; the verifier rebuilds them from checked instruction ranges.
use super::*;

pub(super) struct SeededGraph {
    pub(super) reverse: Vec<Vec<usize>>,
    seeded: Vec<bool>,
    demand: Vec<usize>,
}

impl SeededGraph {
    pub(super) fn new(functions: usize) -> Self {
        Self {
            reverse: vec![Vec::new(); functions],
            seeded: vec![false; functions],
            demand: Vec::new(),
        }
    }

    pub(super) fn observe(&mut self, owner: usize, callee: Callee) {
        let mut edge = |target: FunctionId| self.reverse[target.0 as usize].push(owner);
        match callee {
            Callee::Seeded(plan) => {
                self.seeded[owner] = true;
                for path in plan.paths() {
                    edge(path.prefix.function);
                    edge(path.element.function);
                }
            }
            Callee::Context(site) => {
                // Context stages have the same fully-owned demand obligation.
                self.seeded[owner] = true;
                if let Some(target) = site.callback {
                    edge(target);
                }
            }
            Callee::Stream(site) => {
                self.seeded[owner] = true;
                if let Some(target) = site.callback {
                    edge(target);
                }
            }
            Callee::Query(site) => {
                self.seeded[owner] = true;
                if let Some(target) = site.callback {
                    edge(target);
                }
            }
            Callee::Traversal(site) => {
                self.seeded[owner] = true;
                edge(site.callback);
            }
            Callee::Spectral(site) => {
                self.seeded[owner] = true;
                edge(site.callback);
            }
            Callee::CapturedIndirect { function, .. } => {
                self.seeded[owner] = true;
                edge(function);
            }
            Callee::StagedTuple(plan) => {
                self.seeded[owner] = true;
                for i in 0..plan.width() {
                    if let Some((target, _)) = plan.stage(i) {
                        edge(target.function);
                    }
                }
            }
            Callee::WithEvidence(site) => {
                self.seeded[owner] = true;
                edge(site.function);
            }
            Callee::CapturedChoice(targets) => {
                self.seeded[owner] = true;
                for target in targets {
                    edge(target.function);
                }
            }
            Callee::Native(site)
                if matches!(
                    site.operation,
                    CoreOp::QueryMaterialize | CoreOp::StreamCollect
                ) =>
            {
                // A ready plan can retain a callback outside this image.
                self.demand.push(owner);
            }
            _ => {
                if let Some(target) = callee.direct_function() {
                    edge(target);
                }
            }
        }
    }

    /// A composed action root cannot inherit the synchronous callback
    /// bridge merely because its old native terminal lowered successfully.
    pub(super) fn has_legacy_demand(&self) -> bool {
        !self.demand.is_empty()
    }

    /// Dynamic checked Force may reach any matching action owner. Until
    /// the graph records that separate relation, never combine a seeded
    /// site and out-of-image-capable deferred demand in a whole action image.
    pub(super) fn unsafe_dynamic_action_image(&self) -> bool {
        self.seeded.iter().any(|seeded| *seeded) && !self.demand.is_empty()
    }

    pub(super) fn unsafe_seeded_owners(&self) -> impl Iterator<Item = usize> + '_ {
        let mut reaches_demand = vec![false; self.reverse.len()];
        let mut pending = std::collections::VecDeque::new();
        for &owner in &self.demand {
            if !std::mem::replace(&mut reaches_demand[owner], true) {
                pending.push_back(owner);
            }
        }
        while let Some(owner) = pending.pop_front() {
            for &caller in &self.reverse[owner] {
                if !std::mem::replace(&mut reaches_demand[caller], true) {
                    pending.push_back(caller);
                }
            }
        }
        reaches_demand
            .into_iter()
            .enumerate()
            .filter_map(|(owner, reaches)| (reaches && self.seeded[owner]).then_some(owner))
    }
}
