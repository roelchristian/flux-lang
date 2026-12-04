//! Exact non-escaping startup handoff from an integer Range into ArrayForm.
//! The ordinary image and operand order are still independently verified.
use super::{
    super::{Callee, ExecutableModule, FunctionId, Instruction, Located, Origin, Pc, Reg},
    StartupClaim,
};
use crate::{
    hir::{CoreOp, ExecutionIr, ExprId, ExprKind, KernelFamily},
    types::{Prim, Type},
};

#[derive(Clone, Copy)]
pub(crate) struct StartupRangeForm {
    pub(crate) endpoints: [Reg; 2],
    pub(crate) shape: Reg,
    pub(crate) output: Reg,
    pub(crate) form: ExprId,
    pub(crate) finish: Pc,
}

impl ExecutableModule {
    /// At the Range call both endpoints and the preceding Form shape have
    /// already returned. Require the one immediate consumer with the exact
    /// checked HIR parent, register window and ordinary result settlement.
    pub(crate) fn startup_range_form(
        &self,
        ir: ExecutionIr<'_>,
        owner: FunctionId,
        at: Pc,
    ) -> Option<StartupRangeForm> {
        let StartupClaim::ClosedData(proof) = &self.startup_claim else {
            return None;
        };
        let function = self.functions.get(owner.0 as usize)?;
        let origin = function.origin;
        if !self.islands || !matches!(origin, Origin::Initializer { .. }) || function.arity != 0 {
            return None;
        }
        let end = at.0.checked_add(4)?;
        if at.0 < function.start.0 || end > function.end.0 {
            return None;
        }
        let [range, range_finish, form, form_finish] =
            self.code.get(at.0 as usize..end as usize)?
        else {
            return None;
        };
        let call = |instruction: &Located, op, finish: &Located| {
            let Instruction::Call {
                dest,
                site,
                resume: None,
            } = instruction.op
            else {
                return None;
            };
            let call = self.sites.get(site.0 as usize)?;
            let Callee::Native(native) = call.callee else {
                return None;
            };
            if native.operation != op
                || native.family != KernelFamily::StartupNumericData
                || proof.kernel(origin, instruction.source) != Some(native)
                || native.origin != instruction.source
                || call.lift.is_some()
                || call.evidence != ir.program().node(instruction.source).evidence
                || call.operands.len() != 2
                || finish.source != instruction.source
                || finish.op != Instruction::Finish(dest)
            {
                return None;
            }
            let mut operands = call.operands.iter();
            Some((dest, [operands.next()?, operands.next()?]))
        };
        let (range_result, endpoints) = call(range, CoreOp::Range, range_finish)?;
        let (output, [shape, form_input]) = call(form, CoreOp::ArrayForm, form_finish)?;
        let range_hir = ir.kernel_call(range.source)?;
        let form_hir = ir.kernel_call(form.source)?;
        let &[lo, hi] = range_hir.operands() else {
            return None;
        };
        let &[dimensions, items] = form_hir.operands() else {
            return None;
        };
        let node = |id| ir.program().node(id);
        if items != range.source
            || form_input != range_result
            || self.register_whole(owner, output) != Some(form_hir.result())
            || form_hir.result().array_element() != Some(&Type::Prim(Prim::Z))
            || !matches!(range_hir.result(), Type::Seq(inner) if **inner == Type::Prim(Prim::Z))
            || !matches!(&node(dimensions).ty, Type::Seq(inner) if **inner == Type::Prim(Prim::N))
            || ![lo, hi].into_iter().all(|id| {
                matches!(node(id).kind, ExprKind::Literal(_) | ExprKind::Load(_))
                    && node(id).ty == Type::Prim(Prim::Z)
            })
        {
            return None;
        }
        Some(StartupRangeForm {
            endpoints,
            shape,
            output,
            form: form.source,
            finish: Pc(end - 1),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parser, semantic};

    #[test]
    fn packed_startup_range_requires_exact_owner_and_non_escaping_consumer() {
        let source = include_str!("../../../../../benchmarks/initium_ii/eager-range-cast.flx");
        let syntax = parser::parse(source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_closed_data_islands(ir)
            .unwrap()
            .unwrap();
        let (owner, at, proof) = image
            .functions
            .iter()
            .enumerate()
            .find_map(|(i, function)| {
                let owner = FunctionId(i as u32);
                (function.start.0..function.end.0).find_map(|at| {
                    let at = Pc(at);
                    image
                        .startup_range_form(ir, owner, at)
                        .map(|proof| (owner, at, proof))
                })
            })
            .unwrap();
        assert!(image
            .startup_range_form(ir, FunctionId(u32::MAX), at)
            .is_none());
        assert!(image.startup_range_form(ir, owner, Pc(at.0 + 1)).is_none());
        let instruction = &image.code[at.0 as usize + 2];
        let Instruction::Call { site, .. } = instruction.op else {
            unreachable!();
        };
        let old = image.sites[site.0 as usize].operands;
        let foreign = image
            .sites
            .iter()
            .find_map(|descriptor| match descriptor.callee {
                Callee::Native(native) if native.operation == CoreOp::Range => {
                    Some(descriptor.operands)
                }
                _ => None,
            })
            .unwrap();
        image.sites[site.0 as usize].operands = foreign;
        assert!(image.startup_range_form(ir, owner, at).is_none());
        image.sites[site.0 as usize].operands = old;
        image.code[proof.finish.0 as usize].op = Instruction::Finish(proof.shape);
        assert!(image.startup_range_form(ir, owner, at).is_none());
    }
}
