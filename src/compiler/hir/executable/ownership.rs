//! Program ownership is verified above the independently admitted physical
//! images. Image-local function and instruction numbers are never global IDs.
//! This layer schedules no work and confers no closure on an opaque callback.
use super::{startup::VerifiedStartup, *};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Region {
    Full,
    Island,
    Action,
}

impl Region {
    pub(crate) const ORDER: [Self; 3] = [Self::Full, Self::Island, Self::Action];

    pub(crate) const fn slot(self) -> usize {
        match self {
            Self::Full => 0,
            Self::Island => 1,
            Self::Action => 2,
        }
    }

    fn admits(self, image: &ExecutableModule) -> bool {
        match self {
            Self::Full => !image.islands(),
            Self::Island => image.islands() && !image.general_actions(),
            Self::Action => image.general_actions(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OwnedFunction {
    pub(crate) region: Region,
    pub(crate) function: FunctionId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EntryOwner {
    pub(crate) source: ExprId,
    pub(crate) target: OwnedFunction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StartupOwner {
    /// No eager authored initializer, irrespective of installed shells.
    NoInitializers,
    Verified(Region),
    /// First eager binding that cannot belong to the current VM startup.
    Reference(ExprId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Ingress {
    pub(crate) startup: StartupOwner,
    pub(crate) closed: Option<EntryOwner>,
    pub(crate) scalar: Option<EntryOwner>,
}

pub(crate) struct Ownership {
    pub(crate) ingress: Ingress,
    pub(crate) regions: [Option<RegionOwnership>; 3],
    pub(crate) startup: Option<VerifiedStartup>,
}

/// The transfer origin and its operand/destination contract are independent
/// of whether the runtime executes a compiled, generic, or speculative kernel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Position {
    owner: OwnedFunction,
    pc: Pc,
    source: ExprId,
    dest: Reg,
    finish: Pc,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReturnEdge {
    Immediate,
    /// Release the caller's expression and return after its Finish.
    Ordinary(Pc),
    /// Preserve the caller's expression and resume its exact Finish.
    Retained,
    /// Intermediate stages retain the caller's Finish; the final stage
    /// has an ordinary handoff if it saturates.
    Staged(Option<Pc>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CallOwnership {
    NativeLeaf,
    Ordinary(OwnedFunction),
    Captured {
        target: OwnedFunction,
        prefix: u16,
    },
    CapturedChoice([(OwnedFunction, u16); 2]),
    StagedTuple(Region, TuplePlan),
    DynamicIndirect,
    Seeded {
        first: OwnedFunction,
        second: OwnedFunction,
        alternate: Option<[OwnedFunction; 2]>,
    },
    /// Construction does not invoke a callback or establish terminal ownership.
    DeferredConstruction(Option<OwnedFunction>),
    /// A closed stream/query terminal can demand callbacks in its verified
    /// producer graph even when the terminal descriptor has no callback field.
    VerifiedDemand(Option<OwnedFunction>),
    /// A VM instruction exists, but a reachable callback may enter reference
    /// execution through a legacy bridge. This is not an ownership proof.
    LegacyDemand,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CallClaim {
    position: Position,
    operands: OperandWindow,
    descriptor: Callee,
    target: CallOwnership,
    returns: ReturnEdge,
}

impl CallClaim {
    fn classify(region: Region, callee: Callee) -> CallOwnership {
        use CallOwnership::*;
        let qualify = |function| OwnedFunction { region, function };
        match callee {
            Callee::Scalar(_) | Callee::NativePrefix(_) => NativeLeaf,
            Callee::Native(site)
                if site.family == crate::hir::KernelFamily::DeferredConstructor =>
            {
                DeferredConstruction(None)
            }
            Callee::Native(site) => match site.operation {
                CoreOp::StreamCollect | CoreOp::QueryMaterialize | CoreOp::QueryProfile => {
                    LegacyDemand
                }
                CoreOp::StreamRange
                | CoreOp::StreamFrom
                | CoreOp::StreamMap
                | CoreOp::StreamRepeat
                | CoreOp::StreamTake
                | CoreOp::QueryFrom
                | CoreOp::QueryLimit => DeferredConstruction(None),
                _ => NativeLeaf,
            },
            Callee::Direct(id) | Callee::NominalMethod(id) => Ordinary(qualify(id)),
            Callee::NominalStructure(site) => Ordinary(qualify(site.target)),
            Callee::Shaped(site) => Ordinary(qualify(site.target)),
            Callee::WithEvidence(site) => Ordinary(qualify(site.function)),
            Callee::CapturedIndirect { function, bound } => Captured {
                target: qualify(function),
                prefix: bound,
            },
            Callee::CapturedChoice(targets) => {
                CapturedChoice(targets.map(|target| (qualify(target.function), target.bound)))
            }
            Callee::Indirect => DynamicIndirect,
            Callee::StagedTuple(plan) if plan.owns_native_demand() => VerifiedDemand(None),
            Callee::StagedTuple(TuplePlan::StreamFold { .. }) => NativeLeaf,
            Callee::StagedTuple(plan) => StagedTuple(region, plan),
            Callee::Seeded(plan) => Seeded {
                first: qualify(plan.first.prefix.function),
                second: qualify(plan.first.element.function),
                alternate: plan.alternate.map(|path| {
                    [
                        qualify(path.prefix.function),
                        qualify(path.element.function),
                    ]
                }),
            },
            Callee::Context(site) => DeferredConstruction(site.callback.map(qualify)),
            Callee::Stream(site)
                if site.operation == CoreOp::StreamCollect
                    || site.operation.stream_fold_seed().is_some() =>
            {
                VerifiedDemand(site.callback.map(qualify))
            }
            Callee::Stream(site) => DeferredConstruction(site.callback.map(qualify)),
            Callee::Query(site)
                if matches!(
                    site.operation,
                    CoreOp::QueryMaterialize | CoreOp::QueryProfile
                ) =>
            {
                VerifiedDemand(site.callback.map(qualify))
            }
            Callee::Query(site) => DeferredConstruction(site.callback.map(qualify)),
            Callee::Traversal(site) => VerifiedDemand(Some(qualify(site.callback))),
            Callee::ScalarLift(site) => VerifiedDemand(site.target.map(qualify)),
            Callee::Map(_)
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
            | Callee::RecordUpdate(_) => VerifiedDemand(None),
            Callee::Spectral(site) => VerifiedDemand(site.callback.map(qualify)),
        }
    }

    fn targets(self) -> [Option<OwnedFunction>; 4] {
        use CallOwnership::*;
        match self.target {
            Ordinary(owner) | Captured { target: owner, .. } => [Some(owner), None, None, None],
            CapturedChoice([(a, _), (b, _)]) => [Some(a), Some(b), None, None],
            StagedTuple(region, plan) => {
                let [a, b, c] = plan
                    .owners()
                    .map(|owner| owner.map(|function| OwnedFunction { region, function }));
                [a, b, c, None]
            }
            Seeded {
                first,
                second,
                alternate,
            } => {
                let [third, fourth] = alternate.map_or([None, None], |path| path.map(Some));
                [Some(first), Some(second), third, fourth]
            }
            DeferredConstruction(owner) | VerifiedDemand(owner) => [owner, None, None, None],
            NativeLeaf | DynamicIndirect | LegacyDemand => [None; 4],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ForceTarget {
    Block(OwnedFunction),
    /// Force dispatches the live local block, thunk or contextual plan.
    DynamicAction,
    HostLeaf(HostLeafSite),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ForceClaim {
    position: Position,
    action: Reg,
    target: ForceTarget,
}

#[derive(Debug)]
pub(crate) struct RegionOwnership {
    region: Region,
    bodies: Box<[Option<FunctionId>]>,
    actions: Option<Box<[Option<FunctionId>]>>,
    calls: Box<[CallClaim]>,
    forces: Box<[ForceClaim]>,
}

impl RegionOwnership {
    pub(crate) fn body(&self, source: ExprId) -> Option<FunctionId> {
        self.bodies.get(source.0).copied().flatten()
    }

    pub(crate) fn action(&self, scope: ExprId) -> Option<FunctionId> {
        self.actions.as_ref()?.get(scope.0).copied().flatten()
    }

    /// Resolve only within the already admitted region and caller. A
    /// numerically identical CallId from a sibling image is not authority.
    pub(crate) fn call<'a>(
        &self,
        image: &'a ExecutableModule,
        caller: FunctionId,
        at: Pc,
        instruction: &Located,
    ) -> Option<&'a CallSite> {
        let Instruction::Call { site, dest, .. } = instruction.op else {
            return None;
        };
        let claim = self.calls.get(site.0 as usize)?;
        let actual = image.sites.get(site.0 as usize)?;
        (claim.descriptor == actual.callee
            && claim.operands == actual.operands
            && claim.position.owner
                == (OwnedFunction {
                    region: self.region,
                    function: caller,
                })
            && claim.position.pc == at
            && claim.position.source == instruction.source
            && claim.position.dest == dest)
            .then_some(actual)
    }

    fn collect(
        ir: ExecutionIr<'_>,
        region: Region,
        image: &ExecutableModule,
    ) -> Result<Self, Error> {
        let mut bodies = vec![None; ir.program().arena.len()].into_boxed_slice();
        let mut actions = image.general_actions().then(|| bodies.clone());
        let mut calls = vec![None; image.sites.len()];
        let mut forces = Vec::new();
        for (index, function) in image.functions.iter().enumerate() {
            let owner = OwnedFunction {
                region,
                function: FunctionId(index as u32),
            };
            let body = image.code[function.start.0 as usize].source;
            let previous = if let Origin::ActionBody { scope } = function.origin {
                actions.as_mut().expect("action image")[scope.0].replace(owner.function)
            } else {
                bodies[body.0].replace(owner.function)
            };
            if previous.is_some() {
                return Err(invalid(
                    ir,
                    body,
                    "two executable functions claim the same region source",
                ));
            }
            for raw_pc in function.start.0..function.end.0 {
                let at = Pc(raw_pc);
                let instruction = &image.code[raw_pc as usize];
                let position = |dest| Position {
                    owner,
                    pc: at,
                    source: instruction.source,
                    dest,
                    finish: Pc(raw_pc + 1),
                };
                match instruction.op {
                    Instruction::Call { dest, site, resume } => {
                        let descriptor = &image.sites[site.0 as usize];
                        let target = CallClaim::classify(region, descriptor.callee);
                        let returns = match (resume, target) {
                            (_, CallOwnership::StagedTuple(..)) => ReturnEdge::Staged(resume),
                            (Some(next), _) => ReturnEdge::Ordinary(next),
                            (
                                None,
                                CallOwnership::Seeded { .. } | CallOwnership::VerifiedDemand(_),
                            ) => ReturnEdge::Retained,
                            (None, _) => ReturnEdge::Immediate,
                        };
                        if calls[site.0 as usize]
                            .replace(CallClaim {
                                position: position(dest),
                                operands: descriptor.operands,
                                descriptor: descriptor.callee,
                                target,
                                returns,
                            })
                            .is_some()
                        {
                            return Err(invalid(
                                ir,
                                instruction.source,
                                "two instructions claim the same call descriptor",
                            ));
                        }
                    }
                    Instruction::ForceBlock {
                        dest,
                        action,
                        function,
                    } => forces.push(ForceClaim {
                        position: position(dest),
                        action,
                        target: ForceTarget::Block(OwnedFunction { region, function }),
                    }),
                    Instruction::Action(ActionInstruction::Force { dest, action }) => {
                        let target = match image.factory_force_target(at) {
                            Some((caller, block)) if caller == owner.function => {
                                ForceTarget::Block(OwnedFunction {
                                    region,
                                    function: block.function,
                                })
                            }
                            Some(_) => {
                                return Err(invalid(
                                    ir,
                                    instruction.source,
                                    "factory force has a foreign caller",
                                ));
                            }
                            None => ForceTarget::DynamicAction,
                        };
                        forces.push(ForceClaim {
                            position: position(dest),
                            action,
                            target,
                        })
                    }
                    Instruction::ForceHostLeaf { dest, action, site } => forces.push(ForceClaim {
                        position: position(dest),
                        action,
                        target: ForceTarget::HostLeaf(site),
                    }),
                    _ => {}
                }
            }
        }
        let calls = calls
            .into_iter()
            .collect::<Option<Box<[_]>>>()
            .ok_or_else(|| diagnose(Span::default(), "unclaimed program call descriptor"))?;
        Ok(Self {
            region,
            bodies,
            actions,
            calls,
            forces: forces.into_boxed_slice(),
        })
    }

    fn verify(
        &self,
        ir: ExecutionIr<'_>,
        region: Region,
        image: &ExecutableModule,
    ) -> Result<(), Error> {
        let bad = || {
            diagnose(
                Span::default(),
                "invalid executable region ownership or extent",
            )
        };
        if self.region != region
            || !region.admits(image)
            || self.bodies.len() != ir.program().arena.len()
            || self.actions.as_ref().map(|map| map.len())
                != image.general_actions().then_some(self.bodies.len())
            || self.calls.len() != image.sites.len()
        {
            return Err(bad());
        }
        let function_count = self.bodies.iter().flatten().count()
            + self
                .actions
                .iter()
                .flat_map(|map| map.iter().flatten())
                .count();
        if function_count != image.functions.len() {
            return Err(bad());
        }
        let mut force = self.forces.iter();
        let mut call_count = 0;
        // The independent physical verifier already matched code against
        // authoritative HIR (including exact callback provenance). Rewalk
        // that immutable code, matching each registry entry to its original
        // owning function, instruction and authored completion boundary.
        for (index, function) in image.functions.iter().enumerate() {
            let id = FunctionId(index as u32);
            let owner = OwnedFunction {
                region,
                function: id,
            };
            let body = image.code[function.start.0 as usize].source;
            if match function.origin {
                Origin::ActionBody { scope } => self.action(scope),
                _ => self.body(body),
            } != Some(id)
            {
                return Err(invalid(ir, body, "wrong executable function identity"));
            }
            for pc in function.start.0..function.end.0 {
                let at = Pc(pc);
                let instruction = &image.code[pc as usize];
                let bad = || {
                    invalid(
                        ir,
                        instruction.source,
                        "wrong executable transfer ownership, operands or return",
                    )
                };
                match instruction.op {
                    Instruction::Call { site, dest, resume } => {
                        call_count += 1;
                        let claim = self.calls.get(site.0 as usize).ok_or_else(bad)?;
                        let descriptor = &image.sites[site.0 as usize];
                        let expected_target = CallClaim::classify(region, descriptor.callee);
                        let expected_return =
                            if matches!(expected_target, CallOwnership::StagedTuple(..)) {
                                ReturnEdge::Staged(resume)
                            } else if let Some(next) = resume {
                                ReturnEdge::Ordinary(next)
                            } else if matches!(
                                expected_target,
                                CallOwnership::Seeded { .. } | CallOwnership::VerifiedDemand(_)
                            ) {
                                ReturnEdge::Retained
                            } else {
                                ReturnEdge::Immediate
                            };
                        if claim.descriptor != descriptor.callee
                            || claim.operands != descriptor.operands
                            || claim.target != expected_target
                            || claim.returns != expected_return
                            || claim.targets().into_iter().flatten().any(|target| {
                                target.region != region
                                    || image.functions.get(target.function.0 as usize).is_none_or(
                                        |body| {
                                            !matches!(
                                                body.origin,
                                                Origin::Named { .. }
                                                    | Origin::Scoped { .. }
                                                    | Origin::Anonymous(_)
                                            )
                                        },
                                    )
                            })
                            || !claim.position.matches(owner, at, instruction, dest, image)
                            || !descriptor.operands.in_registers(function.register_count())
                            || resume
                                .is_some_and(|next| next.0 != pc + 2 || next.0 >= function.end.0)
                            || matches!(descriptor.callee, Callee::WithEvidence(proof)
                            if image.return_site(id, at, proof.function).is_none_or(|site| {
                                site.caller != id || site.dest != dest || Some(site.resume) != resume
                            }))
                        {
                            return Err(bad());
                        }
                    }
                    Instruction::ForceBlock {
                        dest,
                        action,
                        function,
                    } => {
                        let claim = force.next().ok_or_else(bad)?;
                        if claim.action != action
                            || claim.target
                                != ForceTarget::Block(OwnedFunction { region, function })
                            || !claim.position.matches(owner, at, instruction, dest, image)
                            || image.return_site(id, at, function).is_none()
                        {
                            return Err(bad());
                        }
                    }
                    Instruction::Action(ActionInstruction::Force { dest, action }) => {
                        let claim = force.next().ok_or_else(bad)?;
                        let expected = match image.factory_force_target(at) {
                            Some((caller, block)) => {
                                if caller != id
                                    || self.action(block.scope) != Some(block.function)
                                    || image.return_site(id, at, block.function).is_none()
                                {
                                    return Err(bad());
                                }
                                ForceTarget::Block(OwnedFunction {
                                    region,
                                    function: block.function,
                                })
                            }
                            None => ForceTarget::DynamicAction,
                        };
                        if claim.action != action
                            || claim.target != expected
                            || !claim.position.matches(owner, at, instruction, dest, image)
                            || image.context_force_site(id, at).is_none()
                        {
                            return Err(bad());
                        }
                    }
                    Instruction::ForceHostLeaf { dest, action, site } => {
                        let claim = force.next().ok_or_else(bad)?;
                        if claim.action != action
                            || claim.target != ForceTarget::HostLeaf(site)
                            || !claim.position.matches(owner, at, instruction, dest, image)
                        {
                            return Err(bad());
                        }
                    }
                    _ => {}
                }
            }
        }
        if force.next().is_some() || call_count != self.calls.len() {
            return Err(bad());
        }
        Ok(())
    }
}

impl Position {
    fn matches(
        self,
        owner: OwnedFunction,
        pc: Pc,
        instruction: &Located,
        dest: Reg,
        image: &ExecutableModule,
    ) -> bool {
        self.owner == owner
            && self.pc == pc
            && self.source == instruction.source
            && self.dest == dest
            && self.finish.0 == pc.0 + 1
            && self.finish.0 < image.functions[owner.function.0 as usize].end.0
            && (dest.0 as usize) < image.functions[owner.function.0 as usize].register_count()
            && image
                .code
                .get(self.finish.0 as usize)
                .is_some_and(|finish| {
                    finish.source == self.source && finish.op == Instruction::Finish(dest)
                })
    }
}

impl OperandWindow {
    fn in_registers(self, total: usize) -> bool {
        self.first
            .index()
            .checked_add(self.len())
            .is_some_and(|end| end <= total)
    }
}

/// Retain the complete island with the schedule proved for that exact image.
pub(crate) struct StartupIsland {
    image: ExecutableModule,
    plan: VerifiedStartup,
}

impl StartupIsland {
    pub(super) fn checked(
        ir: ExecutionIr<'_>,
        image: ExecutableModule,
    ) -> Result<Option<Self>, Error> {
        Ok(VerifiedStartup::claim(ir, &image)?.map(|plan| Self { image, plan }))
    }

    pub(crate) fn select(
        self,
        ir: ExecutionIr<'_>,
        full: Option<&ExecutableModule>,
    ) -> Result<(ExecutableModule, StartupSelection), Error> {
        let full_plan = match full {
            Some(image) => VerifiedStartup::claim(ir, image)?,
            None => None,
        };
        let (region, plan) = match full_plan {
            Some(plan) => (Region::Full, plan),
            None => (Region::Island, self.plan),
        };
        Ok((
            self.image,
            StartupSelection {
                owner: StartupOwner::Verified(region),
                plan: Some(plan),
            },
        ))
    }

    #[cfg(test)]
    pub(super) fn into_image(self) -> ExecutableModule {
        self.image
    }
}

pub(crate) struct StartupSelection {
    owner: StartupOwner,
    plan: Option<VerifiedStartup>,
}

impl StartupSelection {
    pub(crate) fn plan(&self) -> Option<&VerifiedStartup> {
        self.plan.as_ref()
    }
}

pub(crate) fn select_startup(
    ir: ExecutionIr<'_>,
    images: [Option<&ExecutableModule>; 2],
) -> Result<StartupSelection, Error> {
    let first_eager = ir
        .program()
        .groups
        .iter()
        .flatten()
        .find(|def| def.formals.is_empty());
    let mut startup = None;
    let mut scheduled = first_eager.map_or(StartupOwner::NoInitializers, |first| {
        StartupOwner::Reference(first.body)
    });
    for region in [Region::Full, Region::Island] {
        let Some(image) = images[region.slot()] else {
            continue;
        };
        if let Some(plan) = VerifiedStartup::claim(ir, image)? {
            scheduled = StartupOwner::Verified(region);
            startup = Some(plan);
            break;
        }
    }
    Ok(StartupSelection {
        owner: scheduled,
        plan: startup,
    })
}

#[cfg(test)]
pub(crate) fn assemble(
    ir: ExecutionIr<'_>,
    images: [Option<&ExecutableModule>; 3],
) -> Result<Ownership, Error> {
    let selection = select_startup(ir, [images[0], images[1]])?;
    assemble_with_startup(ir, images, selection)
}

/// The only runtime constructor. The caller must use the existing module
/// admission gates; this graph is checked afterwards, before any Eval.
pub(crate) fn assemble_with_startup(
    ir: ExecutionIr<'_>,
    images: [Option<&ExecutableModule>; 3],
    selection: StartupSelection,
) -> Result<Ownership, Error> {
    let StartupSelection {
        owner: mut scheduled,
        plan: mut startup,
    } = selection;
    // A strict action region with early callable shells can own startup
    // after composition has ruled out a separate initializer image.
    if scheduled == StartupOwner::NoInitializers {
        if let Some(image) = images[Region::Action.slot()] {
            if let Some(plan) = VerifiedStartup::claim(ir, image)? {
                scheduled = StartupOwner::Verified(Region::Action);
                startup = Some(plan);
            }
        }
    }
    let mut regions = [None, None, None];
    for region in Region::ORDER {
        let Some(image) = images[region.slot()] else {
            continue;
        };
        if !region.admits(image) {
            return Err(diagnose(
                Span::default(),
                "image does not occupy its owned region",
            ));
        }
        let ownership = RegionOwnership::collect(ir, region, image)?;
        ownership.verify(ir, region, image)?;
        regions[region.slot()] = Some(ownership);
    }
    let entry = ir.program().entry;
    let closed = [Region::Full, Region::Action]
        .into_iter()
        .find_map(|region| {
            let (source, function) = images[region.slot()]?.closed_root_action()?;
            Some(EntryOwner {
                source,
                target: OwnedFunction { region, function },
            })
        });
    let scalar = entry.and_then(|source| {
        let region = Region::Full;
        let function = images[region.slot()]?.scalar_entry(source)?;
        Some(EntryOwner {
            source,
            target: OwnedFunction { region, function },
        })
    });
    let ingress = Ingress {
        startup: scheduled,
        closed,
        scalar,
    };
    verify_ingress(ir, &images, ingress, startup.as_ref())?;
    Ok(Ownership {
        ingress,
        regions,
        startup,
    })
}

fn verify_ingress(
    ir: ExecutionIr<'_>,
    images: &[Option<&ExecutableModule>; 3],
    ingress: Ingress,
    startup: Option<&VerifiedStartup>,
) -> Result<(), Error> {
    let full = images[Region::Full.slot()];
    let action = images[Region::Action.slot()];
    if let Some(image) = action {
        image.verify_action_imports(ir, startup)?;
    }
    let expected_closed = if full
        .is_some_and(|image| matches!(image.entry, Some(Entry::ClosedAction { .. })))
    {
        Some(Region::Full)
    } else if action.is_some_and(|image| matches!(image.entry, Some(Entry::ClosedAction { .. }))) {
        Some(Region::Action)
    } else {
        None
    };
    let scalar_owned = full.is_some_and(|image| matches!(image.entry, Some(Entry::Scalar(_))));
    if ingress.closed.map(|claim| claim.target.region) != expected_closed
        || ingress.scalar.is_some() != scalar_owned
    {
        return Err(diagnose(
            Span::default(),
            "incomplete or shadowed program entry claim",
        ));
    }
    for (entry, closed) in [(ingress.closed, true), (ingress.scalar, false)] {
        let Some(EntryOwner { source, target }) = entry else {
            continue;
        };
        let correct = ir.program().entry == Some(source)
            && images[target.region.slot()].is_some_and(|image| {
                if closed {
                    target.region != Region::Island
                        && image.entry
                            == Some(Entry::ClosedAction {
                                scope: source,
                                tail: target.function,
                            })
                        && image
                            .functions
                            .get(target.function.0 as usize)
                            .is_some_and(|fun| match target.region {
                                Region::Full => {
                                    fun.origin == (Origin::RootActionTail { scope: source })
                                }
                                Region::Action => {
                                    fun.origin == (Origin::ActionBody { scope: source })
                                }
                                Region::Island => false,
                            })
                } else {
                    target.region == Region::Full
                        && image.entry == Some(Entry::Scalar(target.function))
                        && image
                            .functions
                            .get(target.function.0 as usize)
                            .is_some_and(|fun| {
                                fun.origin == Origin::Entry
                                    && image.code[fun.start.0 as usize].source == source
                            })
                }
            });
        if !correct {
            return Err(invalid(ir, source, "incorrect program entry owner"));
        }
    }
    let first_eager = ir
        .program()
        .groups
        .iter()
        .flatten()
        .find(|d| d.formals.is_empty());
    // Initializer presence does not establish execution closure. Recheck the
    // whole startup obligation, including transitive legacy demand, before
    // requiring the corresponding owner. A genuinely qualified plan still
    // cannot be demoted or switched to overlapping sibling coordinates.
    let mut expected_startup = None;
    for region in Region::ORDER {
        if let Some(image) = images[region.slot()] {
            if let Some(plan) = VerifiedStartup::claim(ir, image)? {
                expected_startup = Some((region, plan));
                break;
            }
        }
    }
    let claimed_startup = match ingress.startup {
        StartupOwner::Verified(region) => Some(region),
        _ => None,
    };
    if startup.is_some() != expected_startup.is_some()
        || claimed_startup != expected_startup.as_ref().map(|(region, _)| *region)
    {
        return Err(diagnose(
            Span::default(),
            "missing or ineligible startup claim",
        ));
    }
    match (ingress.startup, startup, first_eager, expected_startup) {
        (
            StartupOwner::Verified(Region::Full | Region::Island),
            Some(schedule),
            Some(_),
            Some((_, expected)),
        )
        | (StartupOwner::Verified(Region::Action), Some(schedule), None, Some((_, expected))) => {
            schedule.verify_selected_plan(&expected)?;
        }
        (StartupOwner::NoInitializers, None, None, None) => {}
        (StartupOwner::Reference(source), None, Some(first), None) if source == first.body => {}
        _ => return Err(diagnose(Span::default(), "incorrect startup region owner")),
    }
    Ok(())
}

fn invalid(ir: ExecutionIr<'_>, source: ExprId, message: &str) -> Error {
    let span = ir
        .program()
        .arena
        .get(source.0)
        .map_or_else(Span::default, |node| node.span);
    diagnose(span, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferred_constructor_family_never_claims_leaf_or_demand_ownership() {
        for operation in [
            CoreOp::StreamWindowMap,
            CoreOp::StreamUnfold,
            CoreOp::QuerySortAsc,
            CoreOp::QueryAggregate,
            CoreOp::QueryReshape,
        ] {
            let site = super::super::super::NativeKernelSite {
                origin: ExprId(0),
                operation,
                family: crate::hir::KernelFamily::DeferredConstructor,
            };
            assert_eq!(
                CallClaim::classify(Region::Island, Callee::Native(site)),
                CallOwnership::DeferredConstruction(None)
            );
        }
    }
    use crate::semantic::{prepare, Mode};

    const SCALAR: &str = "
base := 6n
left(x:n):n := + x base
right(x:n):n := * x base
step(x:n):n := + (left x) (right x)
last := step 5n
! =>
    + 1n last
";

    fn with_scalar(run: impl FnOnce(ExecutionIr<'_>, &ExecutableModule)) {
        let syntax = crate::parser::parse(SCALAR).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = ExecutableModule::admit(ir).unwrap().expect("full image");
        run(ir, &image);
    }

    #[test]
    fn complete_startup_retains_its_plan_and_respects_full_image_priority() {
        with_scalar(|ir, full| {
            let candidate = ExecutableModule::admit_complete_startup_plan(ir)
                .unwrap()
                .unwrap();
            let (island, selection) = candidate.select(ir, Some(full)).unwrap();
            let physical = [Some(full), Some(&island), None];
            let selected = assemble_with_startup(ir, physical, selection).unwrap();
            assert_eq!(
                selected.ingress.startup,
                StartupOwner::Verified(Region::Full)
            );
        });
    }

    #[test]
    fn ingress_rejects_a_startup_plan_from_another_admission() {
        with_scalar(|ir, _| {
            let candidate = ExecutableModule::admit_complete_startup_plan(ir)
                .unwrap()
                .unwrap();
            let (island, selection) = candidate.select(ir, None).unwrap();
            let selected =
                assemble_with_startup(ir, [None, Some(&island), None], selection).unwrap();
            assert_eq!(
                selected.ingress.startup,
                StartupOwner::Verified(Region::Island)
            );

            let syntax = crate::parser::parse(SCALAR).unwrap();
            let foreign = prepare(&syntax, Mode::Script).unwrap();
            let foreign_ir = foreign.execution_ir();
            let foreign_island = ExecutableModule::admit_complete_startup(foreign_ir)
                .unwrap()
                .unwrap();
            assert!(verify_ingress(
                foreign_ir,
                &[None, Some(&foreign_island), None],
                selected.ingress,
                selected.startup.as_ref(),
            )
            .is_err());
        });
    }

    #[test]
    fn unitas_routes_verified_root_and_exact_startup() {
        with_scalar(|ir, full| {
            let physical = [Some(full), None, None];
            let plan = assemble(ir, physical).unwrap();
            let claim = plan.ingress;
            assert_eq!(claim.startup, StartupOwner::Verified(Region::Full));
            let root = claim.closed.expect("closed integral root");
            assert_eq!(root.source, ir.program().entry.unwrap());
            assert_eq!(root.target.region, Region::Full);
            assert!(claim.scalar.is_none());

            let startup = plan.startup.as_ref().unwrap();
            let view = startup.view(ir).unwrap();
            let slots: Vec<_> =
                view.steps()
                    .map(|step| match step {
                        StartupStep::Callable { slot, .. }
                        | StartupStep::Initializer { slot, .. } => slot,
                    })
                    .collect();
            assert_eq!(slots, (0..5).collect::<Vec<_>>());
            assert!(verify_ingress(ir, &physical, claim, Some(startup)).is_ok());
            let mut bad = claim;
            bad.closed = None;
            assert!(verify_ingress(ir, &physical, bad, Some(startup)).is_err());
            let mut bad = claim;
            bad.closed.as_mut().unwrap().target.region = Region::Action;
            assert!(verify_ingress(ir, &physical, bad, Some(startup)).is_err());
            let mut bad = claim;
            bad.startup = StartupOwner::Verified(Region::Island);
            assert!(verify_ingress(ir, &physical, bad, Some(startup)).is_err());
            assert!(verify_ingress(ir, &physical, claim, None).is_err());
            let mut downgrade = claim;
            downgrade.startup = StartupOwner::Reference(
                ir.program()
                    .groups
                    .iter()
                    .flatten()
                    .find(|def| def.formals.is_empty())
                    .unwrap()
                    .body,
            );
            assert!(verify_ingress(ir, &physical, downgrade, None).is_err());
            assert!(assemble(ir, [None, Some(full), None]).is_err());

            // The same ordered groups, lexical slots and image-local IDs
            // are not authority to pair an initializer with a different HIR.
            let text = SCALAR.replace("6n", "9n");
            let syntax = crate::parser::parse(&text).unwrap();
            let prepared = prepare(&syntax, Mode::Script).unwrap();
            let foreign_ir = prepared.execution_ir();
            let foreign_image = ExecutableModule::admit(foreign_ir).unwrap().unwrap();
            assert_eq!(foreign_image.globals, full.globals);
            assert!(startup.view(foreign_ir).is_err());
            assert!(startup
                .verify_attachment(foreign_ir, &foreign_image)
                .is_err());
        });
    }

    #[test]
    fn unitas_accepts_the_distinct_general_action_root() {
        let loaded = crate::modules::load(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/effects/control/owned-cleanup.flx"
        ))
        .unwrap();
        let prepared = loaded.prepare(Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let action = ExecutableModule::admit_actions(ir).unwrap().unwrap();
        let proof = assemble(ir, [None, None, Some(&action)]).unwrap();
        let root = proof.ingress.closed.unwrap();
        assert_eq!(root.target.region, Region::Action);
        assert_eq!(root.source, ir.program().entry.unwrap());
        assert_eq!(
            action.functions[root.target.function.0 as usize].origin,
            Origin::ActionBody { scope: root.source },
        );
    }

    #[test]
    fn unitas_rejects_shifted_windows_and_sibling_coordinates() {
        with_scalar(|ir, full| {
            let mut proof = RegionOwnership::collect(ir, Region::Full, full).unwrap();
            assert!(proof.verify(ir, Region::Full, full).is_ok());
            let (idx, call) = proof
                .calls
                .iter()
                .enumerate()
                .find(|(_, call)| {
                    matches!(call.target, CallOwnership::Ordinary(_)) && call.operands.len() > 0
                })
                .map(|(i, call)| (i, *call))
                .unwrap();
            let CallOwnership::Ordinary(target) = call.target else {
                unreachable!()
            };
            let owner = &full.functions[call.position.owner.function.0 as usize];
            let same_type_dest = owner
                .registers
                .iter()
                .enumerate()
                .find_map(|(index, ty)| {
                    (index != call.position.dest.index()
                        && *ty == owner.registers[call.position.dest.index()])
                    .then_some(Reg(index as u32))
                })
                .unwrap();
            let sibling = full
                .functions
                .iter()
                .enumerate()
                .find_map(|(index, f)| {
                    let id = FunctionId(index as u32);
                    let actual = &full.functions[target.function.0 as usize];
                    (id != target.function && f.arity == actual.arity && f.result == actual.result)
                        .then_some(OwnedFunction {
                            function: id,
                            ..target
                        })
                })
                .unwrap();
            for bad in [
                CallClaim {
                    operands: OperandWindow {
                        first: Reg(call.operands.first.0 + 1),
                        ..call.operands
                    },
                    ..call
                },
                CallClaim {
                    target: CallOwnership::Ordinary(OwnedFunction {
                        region: Region::Island,
                        ..target
                    }),
                    ..call
                },
                CallClaim {
                    target: CallOwnership::Ordinary(sibling),
                    descriptor: Callee::Direct(sibling.function),
                    ..call
                },
                CallClaim {
                    position: Position {
                        dest: same_type_dest,
                        ..call.position
                    },
                    ..call
                },
                CallClaim {
                    position: Position {
                        owner: OwnedFunction {
                            region: Region::Island,
                            ..call.position.owner
                        },
                        ..call.position
                    },
                    ..call
                },
                CallClaim {
                    position: Position {
                        finish: Pc(call.position.finish.0 + 1),
                        ..call.position
                    },
                    ..call
                },
                CallClaim {
                    returns: ReturnEdge::Ordinary(Pc(call.position.finish.0)),
                    ..call
                },
            ] {
                proof.calls[idx] = bad;
                assert!(proof.verify(ir, Region::Full, full).is_err(), "{bad:?}");
            }
            proof.calls[idx] = call;
            proof.verify(ir, Region::Full, full).unwrap();
        });
    }

    #[test]
    fn region_ownership_requires_stored_stream_consumer_to_callback_edge() {
        let source = include_str!("../../../../benchmarks/fluxus_b08/local-alias.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let checked = prepare(&syntax, Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let action = ExecutableModule::admit_strict_actions(ir).unwrap().unwrap();
        let mut proof = RegionOwnership::collect(ir, Region::Action, &action).unwrap();
        proof.verify(ir, Region::Action, &action).unwrap();
        let (index, site, call) = proof
            .calls
            .iter()
            .enumerate()
            .find_map(|(index, call)| match call.descriptor {
                Callee::Stream(site) if site.stored => Some((index, site, *call)),
                _ => None,
            })
            .unwrap();
        let target = OwnedFunction {
            region: Region::Action,
            function: site.callback.unwrap(),
        };
        assert_eq!(call.target, CallOwnership::VerifiedDemand(Some(target)));
        assert_eq!(call.returns, ReturnEdge::Retained);
        for incorrect in [
            CallOwnership::VerifiedDemand(None),
            CallOwnership::VerifiedDemand(Some(OwnedFunction {
                region: Region::Island,
                ..target
            })),
        ] {
            proof.calls[index].target = incorrect;
            assert!(proof.verify(ir, Region::Action, &action).is_err());
        }
        proof.calls[index] = call;
        proof.verify(ir, Region::Action, &action).unwrap();
    }

    #[test]
    fn unitas_distinguishes_exact_deferred_demand_from_an_opaque_bridge() {
        let loaded = crate::modules::load(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/benchmarks/nucleus_ii/ready-in-query.flx"
        ))
        .unwrap();
        let prepared = loaded.prepare(Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let island = ExecutableModule::admit_islands(ir).unwrap().unwrap();
        let mut proof = RegionOwnership::collect(ir, Region::Island, &island).unwrap();
        proof.verify(ir, Region::Island, &island).unwrap();
        let (idx, terminal) = proof.calls.iter().enumerate().find_map(|(i, call)|
            matches!(call.descriptor, Callee::Query(site) if site.operation == CoreOp::QueryMaterialize)
            .then_some((i, *call))).unwrap();
        assert_eq!(terminal.target, CallOwnership::VerifiedDemand(None));
        assert_eq!(terminal.returns, ReturnEdge::Retained);
        let mut forged = terminal;
        forged.target = CallOwnership::NativeLeaf;
        assert!(matches!(
            CallClaim::classify(
                Region::Island,
                Callee::Native(crate::hir::NativeKernelSite {
                    origin: terminal.position.source,
                    operation: CoreOp::QueryMaterialize,
                    family: crate::hir::KernelFamily::Query,
                })
            ),
            CallOwnership::LegacyDemand
        ));
        proof.calls[idx] = forged;
        assert!(proof.verify(ir, Region::Island, &island).is_err());

        proof.calls[idx] = terminal;
        let (idx, seed) = proof
            .calls
            .iter()
            .enumerate()
            .find_map(|(i, call)| {
                matches!(call.target, CallOwnership::Seeded { .. }).then_some((i, *call))
            })
            .unwrap();
        assert!(matches!(
            seed.target,
            CallOwnership::Seeded {
                alternate: None,
                ..
            }
        ));
        // This direct dyadic source may supply the same executable function
        // to both stages. The stages remain separately checked descriptors.
        let Callee::Seeded(mut staged) = seed.descriptor else {
            unreachable!()
        };
        staged.first.prefix.bound = staged.first.prefix.bound.saturating_add(1);
        proof.calls[idx] = CallClaim {
            descriptor: Callee::Seeded(staged),
            ..seed
        };
        assert!(proof.verify(ir, Region::Island, &island).is_err());
    }
}
