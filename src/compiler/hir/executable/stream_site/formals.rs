//! The first formal-supplied cohort: one unary named consumer
//! whose whole body collects its stream. Types constrain, not identify,
//! donors; one unknown call or callable escape seals no terminal. A direct
//! supplier can be an immutable plan read or a checked return of one named
//! factory, directly or through one sealed same-frame publication.
use super::super::startup::StreamStartup;
use super::{PlanProof, StreamSite};
use crate::{
    hir::{
        DirectSlot, EvidencePlan, ExecutionIr, ExprId, ExprKind, HirProgram, LayoutId, LiftMode,
        Step, Target,
    },
    resolve::SymbolId,
    types::Type,
};
use std::collections::HashMap;

const MAX_SUPPLIERS: usize = 16;

#[derive(Clone, Copy)]
struct Terminal {
    origin: super::super::Origin,
    id: ExprId,
    callback: Option<ExprId>,
}

#[derive(Clone, Copy)]
enum SupplierScope {
    Local,
    Startup(StreamStartup),
    ComposedLocalReturned,
}

#[derive(Default)]
pub(in super::super) struct FormalSuppliers {
    terminal: Option<Terminal>,
    // Exact call and actual expression coordinates, not executable register IDs.
    supplies: HashMap<ExprId, ExprId>,
    // A producer call must publish the exact checked ordinary return for
    // this authored operand. Keep these claims distinct from consumer calls.
    returned: HashMap<ExprId, (super::super::Origin, ExprId)>,
}

impl FormalSuppliers {
    pub(in super::super) fn derive(
        source: &HirProgram,
        captura: &super::super::captura::CapturaBindings,
    ) -> Self {
        Self::closed(source, captura, SupplierScope::Local).unwrap_or_default()
    }

    pub(in super::super) fn derive_with_stream(
        source: &HirProgram,
        captura: &super::super::captura::CapturaBindings,
        stream: StreamStartup,
    ) -> Option<Self> {
        Self::closed(source, captura, SupplierScope::Startup(stream))
    }

    pub(in super::super) fn derive_composed_local_return(
        source: &HirProgram,
        captura: &super::super::captura::CapturaBindings,
        proof: super::super::startup::ComposedLocalReturned<'_>,
        imports: &[super::super::StartupImport],
    ) -> Option<Self> {
        if !proof.matches(source, imports) {
            return None;
        }
        Self::closed(source, captura, SupplierScope::ComposedLocalReturned)
    }

    fn closed(
        source: &HirProgram,
        captura: &super::super::captura::CapturaBindings,
        scope: SupplierScope,
    ) -> Option<Self> {
        use super::super::{CoreOp, Origin, MAX_NODES};
        if source.arena.len() > MAX_NODES
            || source.groups.len() > MAX_NODES
            || matches!(scope, SupplierScope::Local)
                && source
                    .groups
                    .iter()
                    .flatten()
                    .any(|def| def.formals.is_empty())
            || source
                .early_callables()
                .is_some_and(|early| !early.positions.is_empty())
        {
            return None;
        }
        let ir = ExecutionIr::from_prepared(source);
        let slots = source.lexical_slots()?;
        let mut consumer = None;
        for (group, defs) in source.groups.iter().enumerate() {
            for (slot, def) in defs.iter().enumerate() {
                let [formal] = def.formals.as_slice() else {
                    continue;
                };
                let Some(call) = ir.kernel_call(def.body) else {
                    continue;
                };
                let [load] = call.operands() else {
                    continue;
                };
                if call.operation() != CoreOp::StreamCollect
                    || call.lift().is_some()
                    || source.node(*load).kind != ExprKind::Load(*formal)
                {
                    continue;
                }

                // A second eligible consumer is outside this intentionally
                // single-recipient cohort; don't pick one by arena order.
                if consumer.is_some() {
                    return None;
                }
                let origin = Origin::Named {
                    group: u32::try_from(group).ok()?,
                    slot: u32::try_from(slot).ok()?,
                };
                let desc = source.callable_descriptor(def.body)?;
                let Type::Fun(input, output) = &def.scheme.ty else {
                    return None;
                };
                let item = input.stream_element()?;
                let binding = slots.binding(*formal)?;
                if !def.scheme.vars.is_empty()
                    || !def.scheme.constraints.is_empty()
                    || !def.scheme.row_lacks.is_empty()
                    || desc.body != def.body
                    || desc.formals.as_ref() != def.formals.as_slice()
                    || desc.declared != def.scheme.ty
                    || desc.open_rows
                    || desc.shape_contract.is_some()
                    || !matches!(desc.evidence, EvidencePlan::Closed)
                    || source.action_effect_contracts().contains_key(&def.symbol)
                    || source
                        .contextual_methods
                        .values()
                        .any(|&symbol| symbol == def.symbol)
                    || binding.layout != slots.entry(def.body)?
                    || binding.index != 0
                    || slots.read(*load) != Some(DirectSlot::Current(0))
                    || &source.node(*load).ty != input.as_ref()
                    || !matches!(output.as_ref(), Type::Seq(result) if result.as_ref() == item)
                    || output.as_ref() != call.result()
                {
                    return None;
                }
                super::super::scalar(item)?;
                consumer = Some((def, origin, *formal, *load, input, output));
            }
        }
        let (def, origin, formal, load, input, output) = consumer?;
        let mut supplies = HashMap::new();
        let mut returned = HashMap::new();
        let mut factory = None;
        let mut saved = None;
        let mut expected = None;
        let is_sealed = |symbol: SymbolId| symbol == def.symbol || symbol == formal;
        for (index, node) in source.arena.iter().enumerate() {
            let id = ExprId(index);
            match &node.kind {
                ExprKind::Load(symbol)
                    if is_sealed(*symbol) && (*symbol != formal || id != load) =>
                {
                    return None;
                }
                ExprKind::Reference(Target::Symbol(symbol) | Target::NominalContext(_, symbol))
                | ExprKind::Call(Target::NominalContext(_, symbol), _)
                    if is_sealed(*symbol) =>
                {
                    return None;
                }
                ExprKind::Call(Target::Symbol(symbol), args) if is_sealed(*symbol) => {
                    let [actual] = args.as_slice() else {
                        return None;
                    };
                    if *symbol != def.symbol
                        || supplies.len() >= MAX_SUPPLIERS
                        || !node.lift_mode.is_none_or(|mode| mode == LiftMode::Scalar)
                        || node
                            .callee_type
                            .as_ref()
                            .is_some_and(|ty| ty != &def.scheme.ty)
                        || &node.ty != output.as_ref()
                        || &source.node(*actual).ty != input.as_ref()
                    {
                        return None;
                    }
                    let local = match source.node(*actual).kind {
                        ExprKind::Load(symbol) => Some(symbol),
                        _ => None,
                    };
                    let callback = if let SupplierScope::Startup(published) = scope {
                        local?;
                        Some(published.supplying_callback(source, *actual)?)
                    } else if let Some(PlanProof {
                        stored: true,
                        callback,
                        ..
                    }) = local
                        .and_then(|_| StreamSite::owned_plan(source, *actual, captura, &Some, true))
                    {
                        callback
                    } else {
                        let producer = if let Some(symbol) = local {
                            if saved.is_some() {
                                return None;
                            }
                            let producer = Self::stored_return(source, captura, symbol, *actual)?;
                            saved = Some((symbol, *actual));
                            producer
                        } else {
                            *actual
                        };
                        let (symbol, owner, argument, callback) =
                            Self::returned_supplier(source, captura, producer)?;
                        if factory.is_some_and(|previous| previous != symbol)
                            || returned.insert(producer, (owner, argument)).is_some()
                        {
                            return None;
                        }
                        factory = Some(symbol);
                        callback
                    };
                    if expected.is_some_and(|prior| prior != callback) {
                        return None;
                    }
                    expected = Some(callback);
                    supplies.insert(id, *actual);
                }
                _ => {}
            }
        }
        if matches!(scope, SupplierScope::ComposedLocalReturned) {
            let (symbol, _) = saved?;
            let action = super::super::PlainAction::admit(source, source.entry?)?;
            let binding = slots.binding(symbol)?;
            // A fallible root places authored steps in its immediate tail.
            // No separate deferred action or nested callable owns this slot.
            if binding.layout != action.layout
                && !action.tail.is_some_and(|tail| {
                    matches!(source.node(tail).kind, ExprKind::Fallible { .. })
                        && slots.block(tail) == Some(binding.layout)
                })
            {
                return None;
            }
        }
        if let Some(factory) = factory {
            // These are closed caller-to-collector chains. A stored return
            // has one publication and one read, not merely one result type
            // or the same deferred callback as a competing supply.
            if saved.is_some() && supplies.len() != 1 {
                return None;
            }
            let sealed =
                |symbol| symbol == factory || saved.is_some_and(|(binding, _)| symbol == binding);
            for (index, node) in source.arena.iter().enumerate() {
                let id = ExprId(index);
                match &node.kind {
                    ExprKind::Load(symbol) if sealed(*symbol) && saved != Some((*symbol, id)) => {
                        return None;
                    }
                    ExprKind::Reference(
                        Target::Symbol(symbol) | Target::NominalContext(_, symbol),
                    )
                    | ExprKind::Call(Target::NominalContext(_, symbol), _)
                        if sealed(*symbol) =>
                    {
                        return None;
                    }
                    ExprKind::Call(Target::Symbol(symbol), _)
                        if sealed(*symbol)
                            && (*symbol != factory || !returned.contains_key(&id)) =>
                    {
                        return None;
                    }
                    _ => {}
                }
            }
        }
        let terminal = Terminal {
            origin,
            id: def.body,
            callback: expected?,
        };
        Some(Self {
            terminal: Some(terminal),
            supplies,
            returned,
        })
    }

    /// Prove one exact authored publication and its later same-frame read.
    /// The verifier also checks that the bytecode publishes that expression
    /// into the binding's slot and reads that slot at this operand.
    fn stored_return(
        source: &HirProgram,
        captura: &super::super::captura::CapturaBindings,
        symbol: SymbolId,
        read: ExprId,
    ) -> Option<ExprId> {
        let slots = source.lexical_slots()?;
        let binding = slots.binding(symbol)?;
        if binding.layout == LayoutId::ROOT
            || slots.read(read) != Some(DirectSlot::Current(binding.index))
        {
            return None;
        }
        let producer = captura.immutable_value(symbol)?;
        if source.node(producer).ty != source.node(read).ty || producer.0 >= read.0 {
            return None;
        }
        // Independently admitted HIR contains contiguous postorder subtrees
        // in authored evaluation order. A current-frame read after this
        // direct step's subtree cannot be in an earlier step or its own RHS.
        let (index, scope) = source
            .arena
            .iter()
            .enumerate()
            .find(|(index, _)| slots.block(ExprId(*index)) == Some(binding.layout))?;
        if read.0 >= index {
            return None;
        }
        let (ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. }) = &scope.kind else {
            return None;
        };
        steps
            .iter()
            .any(|step| match step {
                Step::Define(def) => {
                    def.symbol == symbol && def.formals.is_empty() && def.body == producer
                }
                Step::Evaluate { binding, body } => *binding == Some(symbol) && *body == producer,
            })
            .then_some(producer)
    }

    fn returned_supplier(
        source: &HirProgram,
        captura: &super::super::captura::CapturaBindings,
        actual: ExprId,
    ) -> Option<(SymbolId, super::super::Origin, ExprId, Option<ExprId>)> {
        use super::super::{scalar, Origin};
        let node = source.arena.get(actual.0)?;
        let ExprKind::Call(Target::Symbol(symbol), args) = &node.kind else {
            return None;
        };
        let [argument] = args.as_slice() else {
            return None;
        };
        let slots = source.lexical_slots()?;
        let binding = slots.binding(*symbol)?;
        if binding.layout != LayoutId::ROOT
            || slots.read(actual) != Some(DirectSlot::Root(binding.index))
            || !node.lift_mode.is_none_or(|mode| mode == LiftMode::Scalar)
        {
            return None;
        }
        let (group, slot, def) = source.groups.iter().enumerate().find_map(|(group, defs)| {
            defs.iter()
                .enumerate()
                .find(|(_, def)| def.symbol == *symbol)
                .map(|(slot, def)| (group, slot, def))
        })?;
        let Type::Fun(input, result) = &def.scheme.ty else {
            return None;
        };
        scalar(input)?;
        scalar(result.stream_element()?)?;
        let desc = source.callable_descriptor(def.body)?;
        if def.formals.len() != 1
            || !def.scheme.vars.is_empty()
            || !def.scheme.constraints.is_empty()
            || !def.scheme.row_lacks.is_empty()
            || desc.body != def.body
            || desc.formals.as_ref() != def.formals.as_slice()
            || desc.declared != def.scheme.ty
            || desc.open_rows
            || desc.shape_contract.is_some()
            || !matches!(desc.evidence, EvidencePlan::Closed)
            || source.action_effect_contracts().contains_key(symbol)
            || source.contextual_methods.values().any(|id| id == symbol)
            || node
                .callee_type
                .as_ref()
                .is_some_and(|ty| ty != &def.scheme.ty)
            || &source.arena.get(argument.0)?.ty != input.as_ref()
            || &source.arena.get(def.body.0)?.ty != result.as_ref()
            || &node.ty != result.as_ref()
        {
            return None;
        }

        // Only the whole authored body supplies the plan. Do not traverse
        // a local binding, a branch or a second returned callable here.
        let PlanProof {
            callbacks,
            callback,
            ..
        } = StreamSite::owned_plan(source, def.body, captura, &Some, false)?;
        if callbacks > 1
            || callback
                .is_some_and(|body| !source.groups.iter().flatten().any(|def| def.body == body))
        {
            return None;
        }
        Some((
            *symbol,
            Origin::Named {
                group: u32::try_from(group).ok()?,
                slot: u32::try_from(slot).ok()?,
            },
            *argument,
            callback,
        ))
    }

    pub(in super::super) fn callback_at(&self, id: ExprId) -> Option<Option<ExprId>> {
        self.terminal
            .filter(|site| site.id == id)
            .map(|site| site.callback)
    }

    pub(in super::super) fn verify_supply(
        &mut self,
        source: &HirProgram,
        id: ExprId,
        target: &Target,
        operands: &[ExprId],
        callee: super::super::Callee,
        resolve_body: impl Fn(ExprId) -> Option<super::super::FunctionId>,
    ) -> bool {
        let (origin, actual) = if let Some(returned) = self.returned.remove(&id) {
            returned
        } else if let Some(actual) = self.supplies.remove(&id) {
            let Some(terminal) = self.terminal else {
                return false;
            };
            (terminal.origin, actual)
        } else {
            return true;
        };
        let Some(def) = origin.definition(source) else {
            return false;
        };
        target == &Target::Symbol(def.symbol)
            && operands == [actual]
            && matches!(callee, super::super::Callee::Direct(target)
                if resolve_body(def.body) == Some(target))
    }

    pub(in super::super) fn verified(&self) -> bool {
        self.supplies.is_empty() && self.returned.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::executable::{lower, verify, Binding, Instruction};
    use crate::{parser, semantic};

    const LOCAL_FORMAL: &str =
        include_str!("../../../../../benchmarks/fluxus_b08/local-formal.flx");

    #[test]
    fn stream_formal_independent_admission_rejects_a_same_typed_local_slot_substitution() {
        let syntax = parser::parse(LOCAL_FORMAL).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let bindings = crate::hir::executable::captura::CapturaBindings::new(source, true);
        let proof = FormalSuppliers::derive(source, &bindings);
        assert!(proof.terminal.is_some());
        let mut actuals = proof.supplies.into_values().collect::<Vec<_>>();
        actuals.sort_unstable_by_key(|id| id.0);
        let [first, second] = actuals.as_slice() else {
            panic!("expected two independently proved supplies");
        };
        let mut image = lower::actions_with_imports(ir, vec![]).unwrap();
        verify::module_with_local_streams(ir, &image).unwrap();
        assert!(verify::module(ir, &image).is_err());

        let site = |source| {
            image
                .code
                .iter()
                .enumerate()
                .find_map(|(pc, instruction)| match instruction.op {
                    Instruction::Read {
                        dest,
                        binding: Binding::Lexical(symbol),
                    } if instruction.source == source => Some((pc, dest, symbol)),
                    _ => None,
                })
                .unwrap()
        };
        let (pc, dest, _) = site(*first);
        let (_, _, foreign) = site(*second);
        let original = image.code[pc].op.clone();
        image.code[pc].op = Instruction::Read {
            dest,
            binding: Binding::Lexical(foreign),
        };
        assert!(verify::module_with_local_streams(ir, &image).is_err());
        image.code[pc].op = original;
        verify::module_with_local_streams(ir, &image).unwrap();
    }

    const RETURNED: &str = include_str!("../../../../../benchmarks/fluxus_b08/returned-formal.flx");

    #[test]
    fn returned_stream_formal_rejects_a_same_typed_factory_or_return_register() {
        use crate::hir::executable::{Callee, FunctionId};

        let fixture = RETURNED.replace(
            "drain(plan:",
            "standby(k:n):stream[n] := stream.range 2n k\ndrain(plan:",
        );
        let syntax = parser::parse(&fixture).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let bindings = crate::hir::executable::captura::CapturaBindings::new(source, true);
        let proof = FormalSuppliers::derive(source, &bindings);
        assert!(proof.terminal.is_some());
        let mut returned = proof.returned.into_iter();
        let (producer_call, (origin, _)) = returned.next().unwrap();
        assert!(returned.next().is_none());
        let factory_body = origin.definition(source).unwrap().body;
        let standby_start = fixture.find("stream.range 2n k").unwrap();
        let mut image = lower::actions_with_imports(ir, vec![]).unwrap();
        verify::module_with_local_streams(ir, &image).unwrap();
        assert!(verify::module(ir, &image).is_err());

        let (site, result) = image
            .code
            .iter()
            .find_map(|location| match location.op {
                Instruction::Call { site, dest, .. } if location.source == producer_call => {
                    Some((site.0 as usize, dest))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(
            image.register_whole(FunctionId(0), result),
            Some(&source.node(producer_call).ty)
        );
        let original = image.sites[site].callee;
        let standby = image
            .functions
            .iter()
            .position(|function| {
                function
                    .origin
                    .definition(source)
                    .is_some_and(|def| source.node(def.body).span.start == standby_start)
            })
            .map(|index| FunctionId(index as u32))
            .unwrap();
        assert_ne!(original, Callee::Direct(standby));
        image.sites[site].callee = Callee::Direct(standby);
        assert!(verify::module_with_local_streams(ir, &image).is_err());
        image.sites[site].callee = original;

        // The range passed to map and the mapped return share a type. The
        // verifier must still bind Return to the exact mapped body result.
        let range = ir.kernel_call(factory_body).unwrap().operands()[1];
        assert_eq!(source.node(range).ty, source.node(factory_body).ty);
        let range_register = image
            .code
            .iter()
            .find_map(|location| match location.op {
                Instruction::Call { dest, .. } if location.source == range => Some(dest),
                _ => None,
            })
            .unwrap();
        let return_pc = image
            .code
            .iter()
            .position(|location| {
                location.source == factory_body && matches!(location.op, Instruction::Return(_))
            })
            .unwrap();
        let original = image.code[return_pc].op.clone();
        assert_ne!(original, Instruction::Return(range_register));
        image.code[return_pc].op = Instruction::Return(range_register);
        assert!(verify::module_with_local_streams(ir, &image).is_err());
        image.code[return_pc].op = original;
        verify::module_with_local_streams(ir, &image).unwrap();
    }

    const STORED_RETURN: &str =
        include_str!("../../../../../benchmarks/fluxus_b08/stored-return-formal.flx");

    #[test]
    fn stored_factory_formal_rejects_same_typed_slot_and_publication_substitutions() {
        use crate::hir::executable::{Construct, FunctionId};

        let fixture = STORED_RETURN.replace(
            "    saved := make 3n",
            "    spare := stream.range 7n 8n\n    saved := make 3n",
        );
        let syntax = parser::parse(&fixture).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let bindings = crate::hir::executable::captura::CapturaBindings::new(source, true);
        let proof = FormalSuppliers::derive(source, &bindings);
        assert!(proof.terminal.is_some());
        assert_eq!(proof.supplies.len(), 1);
        assert_eq!(proof.returned.len(), 1);
        let read = *proof.supplies.values().next().unwrap();
        let producer = *proof.returned.keys().next().unwrap();
        let ExprKind::Load(saved) = source.node(read).kind else {
            panic!("expected an exact saved stream read");
        };
        let slots = source.lexical_slots().unwrap();
        let binding = slots.binding(saved).unwrap();
        let spare_start = fixture.find("stream.range 7n 8n").unwrap();
        let (spare, spare_body) = source
            .arena
            .iter()
            .enumerate()
            .find_map(|(index, node)| {
                let (ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. }) = &node.kind
                else {
                    return None;
                };
                if slots.block(ExprId(index)) != Some(binding.layout) {
                    return None;
                }
                steps.iter().find_map(|step| {
                    let (symbol, body) = match step {
                        Step::Define(def) => (def.symbol, def.body),
                        Step::Evaluate { binding, body } => ((*binding)?, *body),
                    };
                    (source.node(body).span.start == spare_start).then_some((symbol, body))
                })
            })
            .unwrap();
        assert_ne!(saved, spare);
        assert_eq!(source.node(producer).ty, source.node(spare_body).ty);
        assert_eq!(slots.binding(spare).unwrap().layout, binding.layout);

        let mut image = lower::actions_with_imports(ir, vec![]).unwrap();
        verify::module_with_local_streams(ir, &image).unwrap();
        assert!(verify::module(ir, &image).is_err());

        let result = |source| {
            image
                .code
                .iter()
                .find_map(|location| match location.op {
                    Instruction::Call { dest, .. } if location.source == source => Some(dest),
                    _ => None,
                })
                .unwrap()
        };
        let producer_result = result(producer);
        let spare_result = result(spare_body);
        assert_eq!(
            image.register_whole(FunctionId(0), producer_result),
            Some(&source.node(producer).ty)
        );
        assert_eq!(
            image.register_whole(FunctionId(0), spare_result),
            Some(&source.node(producer).ty)
        );
        let (read_pc, read_dest) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, item)| match item.op {
                Instruction::Read {
                    dest,
                    binding: Binding::Lexical(symbol),
                } if item.source == read && symbol == saved => Some((pc, dest)),
                _ => None,
            })
            .unwrap();
        let (store_pc, slot, span) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, item)| match item.op {
                Instruction::Construct(Construct::PublishBinding {
                    slot,
                    operand,
                    span,
                }) if operand == producer_result && usize::from(slot) == binding.index => {
                    Some((pc, slot, span))
                }
                _ => None,
            })
            .unwrap();
        for (pc, replacement) in [
            (
                read_pc,
                Instruction::Read {
                    dest: read_dest,
                    binding: Binding::Lexical(spare),
                },
            ),
            (
                store_pc,
                Instruction::Construct(Construct::PublishBinding {
                    slot: u16::try_from(slots.binding(spare).unwrap().index).unwrap(),
                    operand: producer_result,
                    span,
                }),
            ),
            (
                store_pc,
                Instruction::Construct(Construct::PublishBinding {
                    slot,
                    operand: spare_result,
                    span,
                }),
            ),
        ] {
            let original = std::mem::replace(&mut image.code[pc].op, replacement);
            assert_ne!(image.code[pc].op, original);
            assert!(verify::module_with_local_streams(ir, &image).is_err());
            image.code[pc].op = original;
        }
        verify::module_with_local_streams(ir, &image).unwrap();
    }

    #[test]
    fn composed_local_return_requires_exact_startup_read_and_terminal_ownership() {
        use crate::hir::executable::{Callee, CoreOp, ExecutableModule, VerifiedStartup};

        let fixture =
            include_str!("../../../../../benchmarks/fluxus_b08/composed-local-return.flx")
                .replace(
                    "    saved := make 3n",
                    "    spare := stream.range 7n 8n\n    saved := make 3n",
                )
                .replace(
                    "! print (:# rows)",
                    "! print (:# rows)\n    unused := stream.take 0n spare",
                );
        let syntax = parser::parse(&fixture).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let islands = ExecutableModule::admit_islands(ir).unwrap().unwrap();
        let startup = VerifiedStartup::claim(ir, &islands).unwrap().unwrap();
        let imports = startup.action_imports(ir).unwrap();
        let proof = startup
            .composed_local_return(ir, &imports)
            .unwrap()
            .unwrap();
        let generic = ExecutableModule::admit_composed_actions(ir, &startup)
            .unwrap()
            .expect("composed stream lane");
        verify::module_with_startup(ir, &generic, Some(&startup)).unwrap();
        // Exercise the explicit specialization's source/epoch mutations even
        // though normal selection can now use the general callable protocol.
        let mut image =
            lower::actions_with_composed_local_return(ir, imports.clone(), proof).unwrap();
        verify::module_with_composed_local_return(ir, &image, &startup).unwrap();
        assert!(verify::module_with_startup(ir, &image, Some(&startup)).is_err());

        let another = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let another_ir = another.execution_ir();
        let another_island = ExecutableModule::admit_islands(another_ir)
            .unwrap()
            .unwrap();
        let another_startup = VerifiedStartup::claim(another_ir, &another_island)
            .unwrap()
            .unwrap();
        assert!(!proof.matches(another_ir.program(), &imports));
        assert!(verify::module_with_composed_local_return(ir, &image, &another_startup).is_err());
        image.action_imports[0].slot += 1;
        assert!(verify::module_with_composed_local_return(ir, &image, &startup).is_err());
        image.action_imports[0] = imports[0];

        let source = ir.program();
        let bindings = crate::hir::executable::captura::CapturaBindings::new(source, true);
        let formal =
            FormalSuppliers::derive_composed_local_return(source, &bindings, proof, &imports)
                .unwrap();
        let read = *formal.supplies.values().next().unwrap();
        let spare_start = fixture.find("0n spare").unwrap() + 3;
        let spare = source
            .arena
            .iter()
            .find_map(|node| match node.kind {
                ExprKind::Load(symbol) if node.span.start == spare_start => Some(symbol),
                _ => None,
            })
            .unwrap();
        let read_pc = image
            .code
            .iter_mut()
            .find(|instruction| {
                instruction.source == read && matches!(instruction.op, Instruction::Read { .. })
            })
            .unwrap();
        let original = read_pc.op.clone();
        let Instruction::Read { binding, .. } = &mut read_pc.op else {
            unreachable!();
        };
        *binding = Binding::Lexical(spare);
        assert!(verify::module_with_composed_local_return(ir, &image, &startup).is_err());
        image
            .code
            .iter_mut()
            .find(|item| item.source == read && matches!(item.op, Instruction::Read { .. }))
            .unwrap()
            .op = original;

        let (index, terminal) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, site)| match site.callee {
                Callee::Stream(stream) if stream.operation == CoreOp::StreamCollect => {
                    Some((index, stream))
                }
                _ => None,
            })
            .unwrap();
        assert!(terminal.stored && terminal.callback.is_some());
        image.sites[index].callee =
            Callee::Native(crate::hir::NativeKernelSite::admit(ir, terminal.origin).unwrap());
        assert!(verify::module_with_composed_local_return(ir, &image, &startup).is_err());
        image.sites[index].callee = Callee::Stream(terminal);
        verify::module_with_composed_local_return(ir, &image, &startup).unwrap();
    }

    #[test]
    fn unknown_stream_inputs_and_escaping_consumers_do_not_receive_a_formal_certificate() {
        let mixed = LOCAL_FORMAL.replace("later := stream.map &add", "later := stream.map &other");
        let not_local =
            LOCAL_FORMAL.replace("b := drain later", "b := drain (stream.range start 2n)");
        let indirect = LOCAL_FORMAL.replace("b := drain later", "b := @ &drain later");
        for source in [mixed, not_local, indirect] {
            let syntax = parser::parse(&source).unwrap();
            let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
            let ir = prepared.execution_ir();
            let bindings =
                crate::hir::executable::captura::CapturaBindings::new(ir.program(), true);
            assert!(
                FormalSuppliers::derive(ir.program(), &bindings)
                    .terminal
                    .is_none(),
                "{source}"
            );
        }
    }
}
