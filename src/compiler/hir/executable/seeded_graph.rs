//! Seeded continuations only own graphs that cannot call the reference
//! evaluator through a deferred native demand. Lowering supplies its
//! candidate edges; the verifier rebuilds them from checked instruction ranges.
use super::*;

pub(super) struct SeededGraph {
    pub(super) reverse: Vec<Vec<usize>>,
    seeded: Vec<bool>,
    demand: Vec<usize>,
    /// The live target of these calls is not one statically selected body.
    dynamic: Vec<usize>,
}

impl SeededGraph {
    pub(super) fn new(functions: usize) -> Self {
        Self {
            reverse: vec![Vec::new(); functions],
            seeded: vec![false; functions],
            demand: Vec::new(),
            dynamic: Vec::new(),
        }
    }

    pub(super) fn observe(&mut self, owner: usize, callee: Callee) {
        assert!(
            self.try_observe(owner, callee),
            "invalid checked call graph"
        );
    }

    /// Startup can be claimed separately from an executable image's ordinary
    /// functions. Rebuild its call graph from actual instruction ranges and
    /// descriptors, without trusting a lowering flag or unused pool entry.
    pub(super) fn from_image(image: &ExecutableModule) -> Option<Self> {
        let mut graph = Self::new(image.functions.len());
        for (owner, function) in image.functions.iter().enumerate() {
            let body = image
                .code
                .get(function.start.0 as usize..function.end.0 as usize)?;
            for instruction in body {
                if let Instruction::Call { site, .. } = instruction.op {
                    let descriptor = image.sites.get(site.0 as usize)?;
                    if !graph.try_observe(owner, descriptor.callee) {
                        return None;
                    }
                }
            }
        }
        Some(graph)
    }

    fn try_observe(&mut self, owner: usize, callee: Callee) -> bool {
        if owner >= self.seeded.len() {
            return false;
        }
        let mut valid = true;
        let mut edge = |target: FunctionId| {
            if let Some(callers) = self.reverse.get_mut(target.0 as usize) {
                callers.push(owner);
            } else {
                valid = false;
            }
        };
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
                if site.is_dynamic_action() {
                    self.dynamic.push(owner);
                }
                if let Some(target) = site.callback {
                    edge(target);
                }
            }
            Callee::Stream(site) => {
                self.seeded[owner] = true;
                if site.generic {
                    self.dynamic.push(owner);
                }
                if let Some(target) = site.callback {
                    edge(target);
                }
            }
            Callee::Query(site) => {
                self.seeded[owner] = true;
                if site.generic {
                    self.dynamic.push(owner);
                }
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
                if let Some(callback) = site.callback {
                    edge(callback);
                } else {
                    self.dynamic.push(owner);
                }
            }
            Callee::CapturedIndirect { function, .. } => {
                self.seeded[owner] = true;
                edge(function);
            }
            Callee::StagedTuple(plan) => {
                self.seeded[owner] = true;
                if plan.owns_native_demand() {
                    self.dynamic.push(owner);
                }
                for target in plan.owners().into_iter().flatten() {
                    edge(target);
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
            Callee::Map(MapSite {
                method: Some((_, target)),
                ..
            })
            | Callee::NominalMethod(target)
            | Callee::NominalStructure(NominalStructureSite { target, .. })
            | Callee::ScalarLift(ScalarLiftSite {
                target: Some(target),
                ..
            }) => {
                self.seeded[owner] = true;
                edge(target);
            }
            // A complete action image independently owns every possible
            // authored callable body. Dynamic invocation must still forbid
            // combining any such body with a legacy native callback bridge.
            Callee::Indirect
            | Callee::Map(_)
            | Callee::WitnessedContext(_)
            | Callee::Sort(_)
            | Callee::WindowMap(_)
            | Callee::PartialContext(_)
            | Callee::SequenceApplicative(_)
            | Callee::DictionaryComprehension(_)
            | Callee::ContextTraversal(_)
            | Callee::StructuralFold(_)
            | Callee::OrderedTraversal(_)
            | Callee::Numerical(_)
            | Callee::SeqBind(_)
            | Callee::Join(_)
            | Callee::Filter(_)
            | Callee::SequenceReduction(_)
            | Callee::Iterate(_)
            | Callee::DistinctBy(_)
            | Callee::GroupSummary(_)
            | Callee::Group(_)
            | Callee::WindowColumn(_)
            | Callee::TableSelect(_)
            | Callee::TableReshape(_)
            | Callee::Pairwise(_)
            | Callee::CellMap(_)
            | Callee::AxisReduction(_)
            | Callee::DerivedContraction(_)
            | Callee::MultiInput(_)
            | Callee::RecordUpdate(_) => {
                self.seeded[owner] = true;
                self.dynamic.push(owner);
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
            Callee::Direct(target) => edge(target),
            Callee::Shaped(site) => edge(site.target),
            Callee::Scalar(_)
            | Callee::Native(_)
            | Callee::ScalarLift(_)
            | Callee::NativePrefix(_) => {}
        }
        valid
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
        self.owners_reaching_legacy_demand()
            .enumerate()
            .filter_map(|(owner, reaches)| (reaches && self.seeded[owner]).then_some(owner))
    }

    /// Dynamic calls in an incomplete image cannot establish which checked
    /// body they will select. If any body retains legacy demand, conservatively
    /// propagate that possibility through each such call and its callers.
    pub(super) fn owners_reaching_legacy_demand(&self) -> impl Iterator<Item = bool> {
        let mut reaches_demand = vec![false; self.reverse.len()];
        let mut pending = std::collections::VecDeque::new();
        let dynamic = if self.demand.is_empty() {
            &[][..]
        } else {
            self.dynamic.as_slice()
        };
        for &owner in self.demand.iter().chain(dynamic) {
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
        reaches_demand.into_iter()
    }
}
