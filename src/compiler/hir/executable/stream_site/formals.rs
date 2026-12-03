//! The first formal-supplied cohort: one unary named consumer
//! whose whole body collects its stream. Types constrain, not identify,
//! donors; one unknown call or callable escape seals no terminal.
use super::super::startup::StreamStartup;
use super::{PlanProof, StreamSite};
use crate::{
    hir::{DirectSlot, EvidencePlan, ExecutionIr, ExprId, ExprKind, HirProgram, LiftMode, Target},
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

#[derive(Default)]
pub(in super::super) struct FormalSuppliers {
    terminal: Option<Terminal>,
    // Exact call and actual expression coordinates, not executable register IDs.
    supplies: HashMap<ExprId, ExprId>,
}

impl FormalSuppliers {
    pub(in super::super) fn derive(
        source: &HirProgram,
        captura: &super::super::captura::CapturaBindings,
    ) -> Self {
        Self::closed(source, captura, None).unwrap_or_default()
    }

    pub(in super::super) fn derive_with_stream(
        source: &HirProgram,
        captura: &super::super::captura::CapturaBindings,
        stream: StreamStartup,
    ) -> Option<Self> {
        Self::closed(source, captura, Some(stream))
    }

    fn closed(
        source: &HirProgram,
        captura: &super::super::captura::CapturaBindings,
        stream: Option<StreamStartup>,
    ) -> Option<Self> {
        use super::super::{CoreOp, Origin, MAX_NODES};
        if source.arena.len() > MAX_NODES
            || source.groups.len() > MAX_NODES
            || stream.is_none()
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
                        || !matches!(source.node(*actual).kind, ExprKind::Load(_))
                    {
                        return None;
                    }
                    let callback = if let Some(published) = stream {
                        Some(published.supplying_callback(source, *actual)?)
                    } else {
                        let PlanProof {
                            stored: true,
                            callback,
                            ..
                        } = StreamSite::owned_plan(source, *actual, captura, &Some, true)?
                        else {
                            return None;
                        };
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
        let terminal = Terminal {
            origin,
            id: def.body,
            callback: expected?,
        };
        Some(Self {
            terminal: Some(terminal),
            supplies,
        })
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
        let Some(actual) = self.supplies.remove(&id) else {
            return true;
        };
        let Some(def) = self
            .terminal
            .and_then(|site| site.origin.definition(source))
        else {
            return false;
        };
        target == &Target::Symbol(def.symbol)
            && operands == [actual]
            && matches!(callee, super::super::Callee::Direct(target)
                if resolve_body(def.body) == Some(target))
    }

    pub(in super::super) fn verified(&self) -> bool {
        self.supplies.is_empty()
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
