//! One strict eager exact-integer matrix product. The proof only identifies
//! existing authored slots and does not inspect values or alter the schedule.
use super::{ExecutionIr, ExprId, NativeKernelSite, Origin, MAX_NODES};
use crate::{
    builtins::{Availability, Effect},
    core::operation::Operation,
    hir::{CoreOp, DirectSlot, ExprKind, KernelFamily, LayoutId, Target},
    types::{Prim, Type},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super) struct MatmulStartup {
    pub(in super::super) owner: Origin,
    origin: ExprId,
    operands: [ExprId; 2],
    published: [usize; 2],
}

impl MatmulStartup {
    pub(in super::super) fn derive(ir: ExecutionIr<'_>) -> Option<Self> {
        let source = ir.program();
        if source.arena.len() > MAX_NODES || source.groups.len() > MAX_NODES {
            return None;
        }
        let slots = source.lexical_slots()?;
        let mut eager = source.groups.iter().enumerate().flat_map(|(group, defs)| {
            defs.iter().enumerate().filter_map(move |(slot, def)| {
                (def.formals.is_empty()
                    && matches!(
                        source.node(def.body).kind,
                        ExprKind::Call(Target::Builtin(CoreOp::ArrayMatMul), _)
                    ))
                .then_some((group, slot, def))
            })
        });
        let (group, slot, def) = eager.next()?;
        if eager.next().is_some() {
            return None;
        }
        let call = ir.kernel_call(def.body)?;
        let &[left, right] = call.operands() else {
            return None;
        };
        let here = slots.binding(def.symbol)?;
        let node = source.node(def.body);
        let spec = crate::builtins::for_operation(CoreOp::ArrayMatMul)?;
        if here.layout != LayoutId::ROOT
            || node.ty.array_element() != Some(&Type::Prim(Prim::Z))
            || def.scheme.ty != node.ty
            || !def.scheme.vars.is_empty()
            || !def.scheme.constraints.is_empty()
            || !def.scheme.row_lacks.is_empty()
            || call.lift().is_some()
            || call.schema().is_some()
            || node.callee_type.is_some()
            || call.result() != &node.ty
            || spec.arity != 2
            || spec.availability != Availability::Runtime
            || spec.effect != Effect::Pure
            || !matches!(&node.evidence, Some(Operation::Builtin(name)) if name == spec.canonical)
        {
            return None;
        }
        let earlier_matrix = |operand: ExprId| {
            let arg = source.node(operand);
            let ExprKind::Load(symbol) = arg.kind else {
                return None;
            };
            let donor = slots.binding(symbol)?;
            if donor.layout != LayoutId::ROOT
                || donor.index >= here.index
                || slots.read(operand) != Some(DirectSlot::Root(donor.index))
                || arg.ty != node.ty
            {
                return None;
            }
            let predecessor = source
                .groups
                .iter()
                .flatten()
                .find(|def| def.symbol == symbol)?;
            if !predecessor.formals.is_empty()
                || predecessor.scheme.ty != arg.ty
                || source.node(predecessor.body).ty != arg.ty
                || NativeKernelSite::admit_initializer(ir, predecessor.body)?.operation
                    != CoreOp::ArrayForm
            {
                return None;
            }
            let form = ir.kernel_call(predecessor.body)?;
            let [dims, items] = form.operands() else {
                return None;
            };
            let ExprKind::Sequence(dims) = &source.node(*dims).kind else {
                return None;
            };
            let ExprKind::Sequence(items) = &source.node(*items).kind else {
                return None;
            };
            (dims.len() == 2
                && dims
                    .iter()
                    .chain(items)
                    .all(|&id| matches!(source.node(id).kind, ExprKind::Literal(_))))
            .then_some(donor.index)
        };
        Some(Self {
            owner: Origin::Initializer {
                group: u32::try_from(group).ok()?,
                slot: u32::try_from(slot).ok()?,
            },
            origin: def.body,
            operands: [left, right],
            published: [earlier_matrix(left)?, earlier_matrix(right)?],
        })
    }

    pub(in super::super) fn kernel(
        self,
        ir: ExecutionIr<'_>,
        owner: Origin,
        id: ExprId,
    ) -> Option<NativeKernelSite> {
        if (owner, id) != (self.owner, self.origin) {
            return None;
        }
        let source = ir.program();
        let call = ir.kernel_call(id)?;
        let slots = source.lexical_slots()?;
        (call.operation() == CoreOp::ArrayMatMul
            && call.operands() == self.operands
            && self
                .operands
                .iter()
                .zip(self.published)
                .all(|(&operand, slot)| slots.read(operand) == Some(DirectSlot::Root(slot))))
        // Exact array[z] dispatch reaches the existing numerical matrix
        // kernel, not a callable reduction, speculative plan or host effect.
        .then_some(NativeKernelSite {
            origin: id,
            operation: CoreOp::ArrayMatMul,
            family: KernelFamily::StartupData,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{lower, verify, Binding, Callee, ExecutableModule, Instruction};
    use super::super::StartupClaim;
    use super::*;
    use crate::semantic::{prepare, Mode};

    const FIXTURE: &str = include_str!("../../../../../benchmarks/initium_ii/eager-matmul.flx");

    #[test]
    fn initium_eager_matmul_rejects_forged_publication_and_same_type_operand() {
        let parsed = crate::parser::parse(FIXTURE).unwrap();
        let checked = prepare(&parsed, Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let mut image = lower::islands_eager_matmul(ir).unwrap();
        let StartupClaim::Matmul(proof) = &image.startup_claim else {
            panic!("missing eager matrix product certificate");
        };
        let proof = *proof;
        verify::module_with_eager_matmul(ir, &image).unwrap();
        assert!(verify::module(ir, &image).is_err());
        let executable = ExecutableModule::admit_eager_matmul_islands(ir)
            .unwrap()
            .unwrap();
        assert_eq!(
            executable
                .claim_startup(ir)
                .unwrap()
                .unwrap()
                .steps()
                .count(),
            3
        );

        let [left, right] = proof.operands;
        let source = ir.program();
        assert_eq!(source.node(left).ty, source.node(right).ty);
        let ExprKind::Load(left_symbol) = source.node(left).kind else {
            panic!("missing authored left load");
        };
        let (pc, dest) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, at)| match at.op {
                Instruction::Read {
                    dest,
                    binding: Binding::Lexical(_),
                } if at.source == right => Some((pc, dest)),
                _ => None,
            })
            .unwrap();
        let original = std::mem::replace(
            &mut image.code[pc].op,
            Instruction::Read {
                dest,
                binding: Binding::Lexical(left_symbol),
            },
        );
        assert_ne!(original, image.code[pc].op);
        assert!(verify::module_with_eager_matmul(ir, &image).is_err());
        image.code[pc].op = original;

        let site = image.sites.iter_mut().find(|site| {
            matches!(site.callee, Callee::Native(native) if native.origin == proof.origin)
        }).unwrap();
        let Callee::Native(native) = site.callee else {
            unreachable!()
        };
        site.callee = Callee::Native(NativeKernelSite {
            family: KernelFamily::Dense,
            ..native
        });
        assert!(verify::module_with_eager_matmul(ir, &image).is_err());
        image
            .sites
            .iter_mut()
            .find(|site| matches!(site.callee, Callee::Native(site) if site.origin == proof.origin))
            .unwrap()
            .callee = Callee::Native(native);

        let mut forged = proof;
        forged.published.swap(0, 1);
        assert_ne!(forged, proof);
        image.startup_claim = StartupClaim::Matmul(forged);
        assert!(verify::module_with_eager_matmul(ir, &image).is_err());
        image.startup_claim = StartupClaim::Matmul(proof);
        verify::module_with_eager_matmul(ir, &image).unwrap();
    }

    #[test]
    fn initium_eager_matmul_does_not_follow_aliases_admit_two_products_or_convert() {
        let alias = FIXTURE.replace("product := */: a b", "alias := b\nproduct := */: a alias");
        let two = format!("{FIXTURE}other := */: b a\n");
        let real = FIXTURE.replace("z]", "r]").replace("z ", "r ");
        for source in [alias, two, real] {
            let parsed = crate::parser::parse(&source).unwrap();
            let ready = prepare(&parsed, Mode::Script).unwrap();
            let ir = ready.execution_ir();
            assert!(MatmulStartup::derive(ir).is_none(), "{source}");
            assert!(ExecutableModule::admit_eager_matmul_islands(ir)
                .unwrap()
                .is_none());
        }
    }
}
