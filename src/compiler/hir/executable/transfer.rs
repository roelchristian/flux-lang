//! Checked executable return destinations shared by calls and explicit forces.
//! No target PC, register or lexical owner is assembled from a runtime value:
//! the verifier first proves the exact source-relative instruction sequence.

use super::*;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct ReturnSite {
    pub(crate) caller: FunctionId,
    pub(crate) dest: Reg,
    pub(crate) resume: Pc,
}

impl ExecutableModule {
    pub(crate) fn seeded_return_site(
        &self,
        caller: FunctionId,
        at: Pc,
        plan: SeededPlan,
        ir: ExecutionIr<'_>,
    ) -> Option<(super::super::SeededSite, Reg, Pc)> {
        let function = self.functions.get(caller.0 as usize)?;
        if at.0 < function.start.0 || at.0.checked_add(1)? >= function.end.0 {
            return None;
        }
        let located = self.code.get(at.0 as usize)?;
        let Instruction::Call {
            dest,
            site,
            resume: None,
        } = located.op
        else {
            return None;
        };
        let verified = self.sites.get(site.0 as usize)?;
        let source = super::super::SeededSite::admit(ir, located.source)?;
        let resume = Pc(at.0 + 1);
        let finish = self.code.get(resume.0 as usize)?;
        (verified.callee == Callee::Seeded(plan)
            && source.mode == plan.mode
            && verified.operands.len() == source.operands.len()
            && finish.source == source.origin
            && finish.op == Instruction::Finish(dest))
        .then_some((source, dest, resume))
    }

    pub(crate) fn tuple_stage_site(
        &self,
        caller: FunctionId,
        at: Pc,
        plan: TuplePlan,
    ) -> Option<(ReturnSite, Option<EmptyQueryTupleLimit>)> {
        let owner = self.functions.get(caller.0 as usize)?;
        let resume = Pc(at.0.checked_add(1)?);
        if at.0 < owner.start.0 || resume.0 >= owner.end.0 {
            return None;
        }
        let call = self.code.get(at.0 as usize)?;
        let Instruction::Call {
            dest,
            site,
            resume: transfer,
        } = call.op
        else {
            return None;
        };
        let descriptor = self.sites.get(site.0 as usize)?;
        let limit = match descriptor.empty_query_application {
            None => None,
            Some(EmptyQueryApplication::TupleLimit(proof)) if plan.is_dynamic_pair() => Some(proof),
            _ => return None,
        };
        let finish = self.code.get(resume.0 as usize)?;
        let transfer_matches = match plan {
            TuplePlan::StreamFold { .. } => transfer.is_none(),
            TuplePlan::Dynamic { .. } => transfer == resume.0.checked_add(1).map(Pc),
            _ => true,
        };
        (descriptor.callee == Callee::StagedTuple(plan)
            && transfer_matches
            && descriptor.operands.len() == 2
            && finish.source == call.source
            && finish.op == Instruction::Finish(dest))
        .then_some((
            ReturnSite {
                caller,
                dest,
                resume,
            },
            limit,
        ))
    }

    pub(crate) fn indirect_demand_return_site(
        &self,
        caller: FunctionId,
        at: Pc,
    ) -> Option<ReturnSite> {
        let owner = self.functions.get(caller.0 as usize)?;
        let resume = Pc(at.0.checked_add(1)?);
        if !self.generic_calls() || at.0 < owner.start.0 || resume.0 >= owner.end.0 {
            return None;
        }
        let call = self.code.get(at.0 as usize)?;
        let Instruction::Call {
            dest,
            site,
            resume: Some(after),
        } = call.op
        else {
            return None;
        };
        let descriptor = self.sites.get(site.0 as usize)?;
        let finish = self.code.get(resume.0 as usize)?;
        (after.0 == resume.0.checked_add(1)?
            && descriptor.callee == Callee::Indirect
            && descriptor.operands.len() == 2
            && finish.source == call.source
            && finish.op == Instruction::Finish(dest))
        .then_some(ReturnSite {
            caller,
            dest,
            resume,
        })
    }

    pub(crate) fn stream_return_site(
        &self,
        caller: FunctionId,
        at: Pc,
        stream: StreamSite,
    ) -> Option<ReturnSite> {
        self.demand_return_site(caller, at, Callee::Stream(stream))
    }

    pub(crate) fn demand_return_site(
        &self,
        caller: FunctionId,
        at: Pc,
        terminal: Callee,
    ) -> Option<ReturnSite> {
        let (origin, width) = match terminal {
            Callee::Stream(StreamSite {
                operation: CoreOp::StreamCollect,
                origin,
                ..
            })
            | Callee::Query(QuerySite {
                operation: CoreOp::QueryMaterialize | CoreOp::QueryProfile,
                origin,
                ..
            }) => (origin, 1),
            Callee::Stream(StreamSite {
                operation: CoreOp::StreamFold | CoreOp::StreamFoldWith,
                origin,
                ..
            }) => (origin, 3),
            Callee::Traversal(site) => (site.origin, 2),
            Callee::ContextTraversal(site) => (site.origin, 2),
            Callee::StructuralFold(site) => (site.origin, 3),
            Callee::OrderedTraversal(site) => (site.origin, site.arity()),
            Callee::Numerical(site) => (site.origin, site.arity()),
            Callee::Map(site) => (site.origin, 2),
            Callee::WitnessedContext(site) => (site.origin, site.arity()),
            Callee::Sort(site) => (site.origin, 2),
            Callee::WindowMap(site) => (site.origin, site.arity()),
            Callee::PartialContext(site) => (site.origin, site.arity()),
            Callee::SequenceApplicative(site) => (site.origin, site.arity()),
            Callee::DictionaryComprehension(site) => (site.origin, 3),
            Callee::Pairwise(site) => (site.origin, 3),
            Callee::CellMap(site) => (site.origin, site.arity()),
            Callee::AxisReduction(site) => (site.origin, site.arity()),
            Callee::DerivedContraction(site) => (site.origin, 6),
            Callee::MultiInput(site) => (site.origin, site.arity()),
            Callee::ScalarLift(site) => (site.origin, usize::from(site.width)),
            Callee::SeqBind(site) => (site.origin, 2),
            Callee::Join(site) => (site.origin, site.arity()),
            Callee::Filter(site) => (site.origin, 2),
            Callee::SequenceReduction(site) => (site.origin, 2),
            Callee::Iterate(site) => (site.origin, 3),
            Callee::DistinctBy(site) => (site.origin, 2),
            Callee::GroupSummary(site) => (site.origin, site.arity()),
            Callee::Group(site) => (site.origin, site.arity()),
            Callee::WindowColumn(site) => (site.origin, site.arity()),
            Callee::TableSelect(site) => (site.origin, 2),
            Callee::TableReshape(site) => (site.origin, site.arity()),
            Callee::RecordUpdate(site) => (site.origin, 3),
            Callee::Spectral(site) => (site.origin, SpectralSite::WIDTH),
            _ => return None,
        };
        let owner = self.functions.get(caller.0 as usize)?;
        let resume = Pc(at.0.checked_add(1)?);
        if at.0 < owner.start.0 || resume.0 >= owner.end.0 {
            return None;
        }
        let located = self.code.get(at.0 as usize)?;
        let Instruction::Call {
            dest,
            site,
            resume: authored_resume,
        } = located.op
        else {
            return None;
        };
        let expected_resume = match terminal {
            Callee::Map(site) if site.nominal_witness => Some(Pc(at.0.checked_add(2)?)),
            Callee::OrderedTraversal(site) if site.transfers_to_authored() => {
                Some(Pc(at.0.checked_add(2)?))
            }
            Callee::WitnessedContext(_) | Callee::StructuralFold(_) => {
                Some(Pc(at.0.checked_add(2)?))
            }
            _ => None,
        };
        if authored_resume != expected_resume {
            return None;
        }
        let descriptor = self.sites.get(site.0 as usize)?;
        let finish = self.code.get(resume.0 as usize)?;
        (descriptor.callee == terminal
            && descriptor.operands.len() == width
            && origin == located.source
            && finish.source == located.source
            && finish.op == Instruction::Finish(dest))
        .then_some(ReturnSite {
            caller,
            dest,
            resume,
        })
    }

    pub(crate) fn context_force_site(&self, caller: FunctionId, at: Pc) -> Option<ReturnSite> {
        let owner = self.functions.get(caller.0 as usize)?;
        let next = at.0.checked_add(1)?;
        if at.0 < owner.start.0
            || next >= owner.end.0
            || !self.general_actions()
            || !matches!(owner.origin, Origin::ActionBody { .. })
        {
            return None;
        }
        let force = self.code.get(at.0 as usize)?;
        let Instruction::Action(ActionInstruction::Force { dest, .. }) = force.op else {
            return None;
        };
        let finish = self.code.get(next as usize)?;
        (finish.source == force.source && finish.op == Instruction::Finish(dest)).then_some(
            ReturnSite {
                caller,
                dest,
                resume: Pc(next),
            },
        )
    }

    /// The caller's Finish is replaced by the body for a saturated call;
    /// for ForceBlock it remains live through the post-force checkpoint.
    /// The independent structural verifier proves both edges before this
    /// method is available to any evaluator.
    pub(crate) fn return_site(
        &self,
        caller: FunctionId,
        at: Pc,
        callee: FunctionId,
    ) -> Option<ReturnSite> {
        self.checked_return_site(caller, at, callee, false)
    }

    /// Only the VM may use this after comparing the independently verified
    /// caller/callee templates resolved in their respective lexical frames.
    pub(crate) fn instantiated_return_site(
        &self,
        caller: FunctionId,
        at: Pc,
        callee: FunctionId,
    ) -> Option<ReturnSite> {
        if !self.generic_calls() {
            return None;
        }
        self.checked_return_site(caller, at, callee, true)
    }

    pub(crate) fn permits_symbolic_return(&self, at: Pc, callee: FunctionId) -> bool {
        let Some(Instruction::Call { site, .. }) =
            self.code.get(at.0 as usize).map(|node| &node.op)
        else {
            return false;
        };
        self.native_prefix_return(at, callee).is_some()
            || self.empty_extension_return(at, callee).is_some()
            || self.table_materializer_return(at, callee).is_some()
            || self.table_operand_return(at, callee).is_some()
            || self.predicate_return(at, callee).is_some()
            || self.symbolic_plan_return(at, callee).is_some()
            || self.deferred_extension_return(at, callee).is_some()
            || matches!(
                self.sites.get(site.0 as usize).map(|site| site.callee),
                Some(Callee::StagedTuple(TuplePlan::Saturating { target, startup_factory: true, .. }))
                    if target.function == callee
            )
    }

    pub(crate) fn native_prefix_return(&self, at: Pc, callee: FunctionId) -> Option<ExprId> {
        self.direct_return_call(at, callee)?.native_prefix_return
    }

    pub(crate) fn empty_extension_return(&self, at: Pc, callee: FunctionId) -> Option<ExprId> {
        self.direct_return_call(at, callee)?.empty_extension_return
    }

    pub(crate) fn table_materializer_return(&self, at: Pc, callee: FunctionId) -> Option<ExprId> {
        self.direct_return_call(at, callee)?
            .table_materializer_return
    }

    pub(crate) fn table_operand_return(
        &self,
        at: Pc,
        callee: FunctionId,
    ) -> Option<TableOperandReturn> {
        self.direct_return_call(at, callee)?.table_operand_return
    }

    pub(crate) fn predicate_return(&self, at: Pc, callee: FunctionId) -> Option<ExprId> {
        self.direct_return_call(at, callee)?.predicate_return
    }

    pub(crate) fn symbolic_plan_return(
        &self,
        at: Pc,
        callee: FunctionId,
    ) -> Option<EmptyQueryReturn> {
        let proof = self.direct_return_call(at, callee)?.symbolic_plan_return?;
        let target = self.functions.get(callee.0 as usize)?;
        (self.code.get(target.start.0 as usize)?.source == proof.body).then_some(proof)
    }

    pub(crate) fn deferred_extension_return(
        &self,
        at: Pc,
        callee: FunctionId,
    ) -> Option<DeferredExtensionResult> {
        let located = self.code.get(at.0 as usize)?;
        let Instruction::Call {
            dest,
            site,
            resume: Some(resume),
        } = located.op
        else {
            return None;
        };
        let call = self.sites.get(site.0 as usize)?;
        let proof = call.deferred_extension?;
        let target = self.functions.get(callee.0 as usize)?;
        let finish = self.code.get(at.0.checked_add(1)? as usize)?;
        let exact_target = match call.callee {
            Callee::Direct(known) => {
                known == callee && call.operands.len() == usize::from(target.arity)
            }
            Callee::Indirect => target.arity == 1 && call.operands.len() == 2,
            _ => false,
        };
        (exact_target
            && self.code.get(target.start.0 as usize)?.source == proof.callee_body
            && resume.0 == at.0.checked_add(2)?
            && finish.source == located.source
            && finish.op == Instruction::Finish(dest))
        .then_some(proof.result)
    }

    fn direct_return_call(&self, at: Pc, callee: FunctionId) -> Option<&CallSite> {
        let located = self.code.get(at.0 as usize)?;
        let Instruction::Call {
            dest,
            site,
            resume: Some(resume),
        } = located.op
        else {
            return None;
        };
        let call = self.sites.get(site.0 as usize)?;
        let target = self.functions.get(callee.0 as usize)?;
        let finish = self.code.get(at.0.checked_add(1)? as usize)?;
        if call.callee != Callee::Direct(callee)
            || call.operands.len() != usize::from(target.arity)
            || resume.0 != at.0.checked_add(2)?
            || finish.source != located.source
            || finish.op != Instruction::Finish(dest)
        {
            return None;
        }
        Some(call)
    }

    fn checked_return_site(
        &self,
        caller: FunctionId,
        at: Pc,
        callee: FunctionId,
        instantiated: bool,
    ) -> Option<ReturnSite> {
        let owner = self.functions.get(caller.0 as usize)?;
        let target = self.functions.get(callee.0 as usize)?;
        let index = at.0 as usize;
        if at.0 < owner.start.0 || at.0 >= owner.end.0 {
            return None;
        }
        let instruction = self.code.get(index)?;
        let (dest, resume) = match instruction.op {
            Instruction::Call {
                dest,
                site,
                resume: Some(resume),
            } => {
                let descriptor = self.sites.get(site.0 as usize)?;
                let ordinary_target = match descriptor.callee {
                    Callee::Direct(known)
                    | Callee::CapturedIndirect {
                        function: known, ..
                    } => known == callee,
                    Callee::Shaped(site) => {
                        site.target == callee && site.origin == instruction.source
                    }
                    Callee::WithEvidence(proof) => {
                        proof.function == callee
                            && descriptor.operands.len() == usize::from(target.arity)
                            && matches!(target.origin, Origin::Named { .. })
                            && resume.0 == at.0.checked_add(2)?
                    }
                    Callee::NominalMethod(function) => {
                        function == callee
                            && descriptor.operands.len() == usize::from(target.arity)
                            && matches!(target.origin, Origin::Named { .. })
                            && resume.0 == at.0.checked_add(2)?
                    }
                    Callee::NominalStructure(site) => {
                        site.target == callee
                            && site.origin == instruction.source
                            && descriptor.operands.len() + usize::from(site.collect)
                                == usize::from(target.arity)
                            && matches!(target.origin, Origin::Named { .. })
                            && resume.0 == at.0.checked_add(2)?
                    }
                    Callee::StructuralFold(site) => {
                        matches!(
                            site.shape,
                            crate::core::operation::TraversalShape::Abstract(_)
                        ) && site.origin == instruction.source
                            && target.arity == 3
                            && descriptor.operands.len() == 3
                            && matches!(target.origin, Origin::Named { .. })
                            && resume.0 == at.0.checked_add(2)?
                    }
                    Callee::OrderedTraversal(site) => {
                        site.transfers_to_authored()
                            && site.origin == instruction.source
                            && target.arity == 2
                            && descriptor.operands.len() == site.arity()
                            && matches!(target.origin, Origin::Named { .. })
                            && resume.0 == at.0.checked_add(2)?
                    }
                    Callee::Map(site) => {
                        site.origin == instruction.source
                            && (site.nominal_witness
                                || site.method.is_some_and(|(_, function)| function == callee))
                            && matches!(target.origin, Origin::Named { .. })
                            && target.arity == 2
                            && descriptor.operands.len() == 2
                            && resume.0 == at.0.checked_add(2)?
                    }
                    Callee::WitnessedContext(site) => {
                        site.origin == instruction.source
                            && matches!(target.origin, Origin::Named { .. })
                            && usize::from(target.arity)
                                == site.arity()
                                    + usize::from(
                                        site.source_head.is_some()
                                            && site.form
                                                == crate::core::operation::ContextForm::Collect,
                                    )
                            && descriptor.operands.len() == site.arity()
                            && resume.0 == at.0.checked_add(2)?
                    }
                    Callee::CapturedChoice(targets) => targets.iter().any(|t| {
                        t.function == callee && t.bound.checked_add(1) == Some(target.arity)
                    }),
                    Callee::StagedTuple(TuplePlan::Dynamic { .. }) => {
                        self.generic_calls()
                            && descriptor.operands.len() == 2
                            && resume.0 == at.0.checked_add(2)?
                    }
                    Callee::StagedTuple(plan) => plan.final_target().is_some_and(|t| {
                        t.function == callee && t.bound.checked_add(1) == Some(target.arity)
                    }),
                    Callee::Indirect => true,
                    _ => false,
                };
                if !ordinary_target
                    || !matches!(
                        target.origin,
                        Origin::Named { .. } | Origin::Scoped { .. } | Origin::Anonymous(_)
                    )
                {
                    return None;
                }
                (dest, resume)
            }
            Instruction::ForceBlock { dest, function, .. } if function == callee => {
                if !matches!(target.origin, Origin::NestedActionBody { .. }) {
                    return None;
                }
                (dest, Pc(at.0.checked_add(1)?))
            }
            Instruction::Action(ActionInstruction::Force { dest, .. })
                if matches!(owner.origin, Origin::ActionBody { .. })
                    && matches!(target.origin, Origin::ActionBody { .. }) =>
            {
                (dest, Pc(at.0.checked_add(1)?))
            }
            _ => return None,
        };
        let dest_type = *owner.registers.get(usize::from(dest.0))?;
        let compatible = instantiated
            || dest_type == target.result
            || self.generic_calls()
                && matches!(
                    instruction.op,
                    Instruction::Call { .. } | Instruction::Action(ActionInstruction::Force { .. })
                )
                && self.equivalent_register_types(dest_type, target.result);
        if resume.0 <= at.0
            || resume.0 >= owner.end.0
            || !compatible
            || self.code.get(index + 1)?.op != Instruction::Finish(dest)
            || self.code.get(index + 1)?.source != instruction.source
        {
            return None;
        }
        Some(ReturnSite {
            caller,
            dest,
            resume,
        })
    }
}
