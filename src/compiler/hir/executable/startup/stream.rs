//! The strictly selected eager stream constructor subset. Its certificate
//! contains only authoritative HIR/lexical coordinates, never a machine PC.
//! It is not permission to evaluate a callback or to pull a stream item.
use super::super::{scalar, CoreOp, ExecutionIr, ExprId, Origin, MAX_NODES};
use super::StartupImport;
use crate::{
    hir::{
        DirectSlot, EvidencePlan, ExprKind, HirProgram, KernelFamily, LayoutId, NativeKernelSite,
        Target,
    },
    types::Type,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super) struct StreamStartup {
    pub(in super::super) import: StartupImport,
    pub(in super::super) callback_body: ExprId,
    owner: Origin,
    from: ExprId,
}

impl StreamStartup {
    pub(in super::super) fn derive(ir: ExecutionIr<'_>) -> Option<Self> {
        let source = ir.program();
        source.entry?;
        if source.arena.len() > MAX_NODES
            || source.groups.len() > MAX_NODES
            || source
                .early_callables()
                .is_some_and(|plan| !plan.positions.is_empty())
        {
            return None;
        }
        let mut eager = source.groups.iter().enumerate().flat_map(|(group, defs)| {
            defs.iter()
                .enumerate()
                .filter_map(move |(slot, def)| def.formals.is_empty().then_some((group, slot, def)))
        });
        let (group, slot, def) = eager.next()?;
        if eager.next().is_some()
            || !def.scheme.vars.is_empty()
            || !def.scheme.constraints.is_empty()
            || !def.scheme.row_lacks.is_empty()
            || def.scheme.ty != source.node(def.body).ty
        {
            return None;
        }
        let slots = source.lexical_slots()?;
        let publication = slots.binding(def.symbol)?;
        if publication.layout != LayoutId::ROOT {
            return None;
        }
        let map = ir.kernel_call(def.body)?;
        let [reference, from] = map.operands() else {
            return None;
        };
        native(ir, def.body, CoreOp::StreamMap)?;
        let source_call = ir.kernel_call(*from)?;
        let [items] = source_call.operands() else {
            return None;
        };
        native(ir, *from, CoreOp::StreamFrom)?;

        let Type::Fun(input, output) = &source.node(*reference).ty else {
            return None;
        };
        scalar(input)?;
        scalar(output)?;
        let Type::Seq(item) = &source.node(*items).ty else {
            return None;
        };
        if !matches!(source.node(*items).kind, ExprKind::Sequence(_))
            || item != input
            || source_call.result().stream_element()? != input.as_ref()
            || map.result().stream_element()? != output.as_ref()
        {
            return None;
        }
        let ExprKind::Reference(Target::Symbol(callback)) = source.node(*reference).kind else {
            return None;
        };
        let installed = slots.binding(callback)?;
        if installed.layout != LayoutId::ROOT
            || installed.index >= publication.index
            || slots.read(*reference) != Some(DirectSlot::Root(installed.index))
        {
            return None;
        }
        let callable = source
            .groups
            .iter()
            .flatten()
            .find(|def| def.symbol == callback)?;
        let desc = source.callable_descriptor(callable.body)?;
        if callable.formals.len() != 1
            || !callable.scheme.vars.is_empty()
            || !callable.scheme.constraints.is_empty()
            || !callable.scheme.row_lacks.is_empty()
            || source.action_effect_contracts().contains_key(&callback)
            || source.contextual_methods.values().any(|&id| id == callback)
            || desc.body != callable.body
            || desc.formals.as_ref() != callable.formals.as_slice()
            || desc.declared != callable.scheme.ty
            || desc.declared != source.node(*reference).ty
            || desc.open_rows
            || desc.shape_contract.is_some()
            || !matches!(desc.evidence, EvidencePlan::Closed)
        {
            return None;
        }
        Some(Self {
            owner: Origin::Initializer {
                group: u32::try_from(group).ok()?,
                slot: u32::try_from(slot).ok()?,
            },
            import: StartupImport {
                slot: publication.index,
                symbol: def.symbol,
                body: def.body,
            },
            callback_body: callable.body,
            from: *from,
        })
    }

    pub(in super::super) fn supplying_callback(
        self,
        source: &HirProgram,
        actual: ExprId,
    ) -> Option<ExprId> {
        let slots = source.lexical_slots()?;
        let bound = slots.binding(self.import.symbol)?;
        let node = source.node(actual);
        (bound.layout == LayoutId::ROOT
            && bound.index == self.import.slot
            && node.kind == ExprKind::Load(self.import.symbol)
            && slots.read(actual) == Some(DirectSlot::Root(self.import.slot))
            && node.ty == source.node(self.import.body).ty)
            .then_some(self.callback_body)
    }

    pub(in super::super) fn kernel(
        self,
        ir: ExecutionIr<'_>,
        owner: Origin,
        id: ExprId,
    ) -> Option<NativeKernelSite> {
        if owner != self.owner {
            return None;
        }
        let op = if id == self.import.body {
            CoreOp::StreamMap
        } else if id == self.from {
            CoreOp::StreamFrom
        } else {
            return None;
        };
        native(ir, id, op)
    }
}

fn native(ir: ExecutionIr<'_>, id: ExprId, operation: CoreOp) -> Option<NativeKernelSite> {
    use crate::{
        builtins::{Availability, Effect},
        core::operation::Operation,
    };
    let descriptor = ir.kernel_call(id)?;
    let source = ir.program().node(id);
    let spec = crate::builtins::for_operation(operation)?;
    // These two particular kernels retain their operands without traversing
    // them. Do not add a general stream operation to the callback-free table.
    (descriptor.operation() == operation
        && descriptor.lift().is_none()
        && descriptor.schema().is_none()
        && descriptor.result() == &source.ty
        && spec.arity == descriptor.operands().len()
        && spec.availability == Availability::Runtime
        && spec.effect == Effect::Pure
        && matches!(&source.evidence, Some(Operation::Builtin(name)) if name == spec.canonical))
    .then_some(NativeKernelSite {
        origin: id,
        operation,
        family: KernelFamily::StartupData,
    })
}

#[cfg(test)]
mod tests {
    use super::super::StartupClaim;
    use super::*;
    use crate::hir::executable::{lower, verify, Callee, ExecutableModule, VerifiedStartup};
    use crate::{parser, semantic};

    const FROZEN: &str = include_str!("../../../../../tests/fixtures/streams/opaque.flx");

    #[test]
    fn startup_stream_attachment_rejects_changed_root_slots_and_terminal_demand() {
        let syntax = parser::parse(FROZEN).unwrap();
        let plan = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = plan.execution_ir();
        let mut image = lower::islands_stream_startup(ir).expect("inert initializer image");
        verify::module_with_stream_startup(ir, &image).unwrap();
        assert!(verify::module(ir, &image).is_err());
        let lease = VerifiedStartup::claim(ir, &image).unwrap().unwrap();
        lease.verify_attachment(ir, &image).unwrap();
        let proof = image.startup_claim.stream().unwrap();
        let mut forged = proof;
        forged.import.slot += 1;
        image.startup_claim = StartupClaim::Stream(forged);
        assert!(verify::module_with_stream_startup(ir, &image).is_err());
        assert!(lease.verify_attachment(ir, &image).is_err());
        image.startup_claim = StartupClaim::Stream(proof);
        let site = image
            .sites
            .iter_mut()
            .find(|site| matches!(site.callee, Callee::Native(kernel) if kernel.operation == CoreOp::StreamMap))
            .unwrap();
        let original = site.callee;
        let Callee::Native(mut forged) = original else {
            unreachable!()
        };
        forged.operation = CoreOp::StreamCollect;
        site.callee = Callee::Native(forged);
        assert!(verify::module_with_stream_startup(ir, &image).is_err());

        let foreign = FROZEN.replace("[1z 2z]", "[1z 3z]");
        let other_syntax = parser::parse(&foreign).unwrap();
        let other = semantic::prepare(&other_syntax, semantic::Mode::Script).unwrap();
        assert!(lease.view(other.execution_ir()).is_err());
        // Ordinary source-certified constructors can now publish the same
        // inert stream without the specialized startup recipe. This does not
        // grant ownership of a terminal or any retained callback.
        let ordinary = ExecutableModule::admit_islands(ir).unwrap().unwrap();
        verify::module(ir, &ordinary).unwrap();
        let ordinary_startup = VerifiedStartup::claim(ir, &ordinary).unwrap().unwrap();
        ordinary_startup.verify_attachment(ir, &ordinary).unwrap();
    }

    #[test]
    fn imported_stream_terminal_rejects_a_same_type_nonpublication_and_missing_lease() {
        let syntax = parser::parse(FROZEN).unwrap();
        let plan = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = plan.execution_ir();
        let image = ExecutableModule::admit_stream_startup_islands(ir)
            .unwrap()
            .unwrap();
        let lease = VerifiedStartup::claim(ir, &image).unwrap().unwrap();
        let mut action = ExecutableModule::admit_composed_actions(ir, &lease)
            .unwrap()
            .unwrap();
        verify::module_with_startup(ir, &action, Some(&lease)).unwrap();
        assert!(verify::module(ir, &action).is_err());
        let proof = image.startup_claim.stream().unwrap();
        let [import] = action.action_imports.as_mut_slice() else {
            panic!("expected one published stream");
        };
        let correct = *import;
        assert_eq!(correct, proof.import);
        // For frozen addone the output and input stream element types are
        // identical, but the source call has no published lexical identity.
        assert_eq!(
            ir.program().node(proof.from).ty,
            ir.program().node(proof.import.body).ty
        );
        import.body = proof.from;
        assert!(verify::module_with_startup(ir, &action, Some(&lease)).is_err());
        action.action_imports[0] = correct;
        verify::module_with_startup(ir, &action, Some(&lease)).unwrap();
    }

    #[test]
    fn startup_stream_certificate_does_not_admit_eager_collect_or_nested_carriers() {
        for replacement in [
            "stream.collect (stream.map &addone (stream.from [1z 2z]))",
            ".{plan := stream.map &addone (stream.from [1z 2z])}",
            "stream.map &addone (stream.map &addone (stream.from [1z 2z]))",
        ] {
            // Remove the use of the original stream so this is a valid HIR
            // negative even when the proposed initializer type changes.
            let source = FROZEN
                .replace("stream.map &addone (stream.from [1z 2z])", replacement)
                .replace("! print (drain src)", "! print 1z");
            let syntax = parser::parse(&source).unwrap();
            let plan = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
            assert!(
                StreamStartup::derive(plan.execution_ir()).is_none(),
                "{source}"
            );
        }
    }
}
