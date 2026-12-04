//! One replay-safe startup comparison over an already-published real array.
use super::{
    super::{
        ready_packed::ReadyPackedEntry, Binding, Callee, ExecutableModule, FunctionId, Instruction,
        Located, Origin, Pc, Reg,
    },
    StartupClaim,
};
use crate::{
    hir::{CoreOp, ExecutionIr, KernelFamily, LiftMode},
    types::{Prim, Type},
};

impl ExecutableModule {
    /// Select only the authored initializer `<= (-: a) a`. Independently
    /// verified ordinary bytecode remains the complete fallback. There are
    /// no producers to replay or callbacks to schedule in this suffix.
    pub(crate) fn startup_ready_comparison(
        &self,
        ir: ExecutionIr<'_>,
        owner: FunctionId,
        at: Pc,
    ) -> Option<ReadyPackedEntry> {
        let StartupClaim::ClosedData(proof) = &self.startup_claim else {
            return None;
        };
        let function = self.functions.get(owner.0 as usize)?;
        let origin = function.origin;
        if !self.islands
            || function.start != at
            || function.arity != 0
            || !matches!(origin, Origin::Initializer { .. })
        {
            return None;
        }
        let [entry, neg_enter, lhs_enter, lhs_read, lhs_finish, negate, neg_finish, rhs_enter, rhs_read, rhs_finish, compare, end, ret] =
            self.code.get(at.0 as usize..function.end.0 as usize)?
        else {
            return None;
        };
        let source = ir.program();
        if origin.definition(source)?.body != compare.source
            || entry.source != compare.source
            || entry.op != Instruction::Enter
        {
            return None;
        }
        let native = |instruction: &Located, operation, lift, next: &Located| {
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
            let checked = ir.kernel_call(instruction.source)?;
            let node = source.node(instruction.source);
            (native.operation == operation
                && native.family == KernelFamily::StartupNumericData
                && native.origin == instruction.source
                && proof.kernel(origin, instruction.source) == Some(native)
                && call.lift == Some(lift)
                && checked.lift() == Some(lift)
                && call.evidence == node.evidence
                && next.source == instruction.source
                && next.op == Instruction::Finish(dest))
            .then_some((dest, call.operands, checked))
        };
        let (out, operands, le) = native(compare, CoreOp::Le, LiftMode::ArrayPair, end)?;
        let (neg, neg_operands, negation) =
            native(negate, CoreOp::Negate, LiftMode::LeftArray, neg_finish)?;
        let &[neg_src, rhs_src] = le.operands() else {
            return None;
        };
        let &[lhs_src] = negation.operands() else {
            return None;
        };
        if operands.len() != 2 || neg_operands.len() != 1 || neg_src != negate.source {
            return None;
        }
        let mut operands = operands.iter();
        if operands.next()? != neg {
            return None;
        }
        let rhs = operands.next()?;
        let lhs = neg_operands.iter().next()?;
        let symbol = proof.same_ready_real_publication(origin, lhs_src, rhs_src)?;
        let read = |enter: &Located, load: &Located, finish: &Located, id, dest: Reg| {
            enter.source == id
                && enter.op == Instruction::Enter
                && load.source == id
                && load.op
                    == Instruction::Read {
                        dest,
                        binding: Binding::Lexical(symbol),
                    }
                && finish.source == id
                && finish.op == Instruction::Finish(dest)
                && self
                    .register_whole(owner, dest)
                    .is_some_and(|ty| ty.array_element() == Some(&Type::Prim(Prim::R)))
        };
        if neg_enter.source != neg_src
            || neg_enter.op != Instruction::Enter
            || !read(lhs_enter, lhs_read, lhs_finish, lhs_src, lhs)
            || !read(rhs_enter, rhs_read, rhs_finish, rhs_src, rhs)
            || negation.result().array_element() != Some(&Type::Prim(Prim::R))
            || self.register_whole(owner, neg) != Some(negation.result())
            || le.result().array_element() != Some(&Type::Prim(Prim::B))
            || self.register_whole(owner, out) != Some(le.result())
            || function.registers.get(usize::from(out.0)) != Some(&function.result)
            || ret.source != compare.source
            || ret.op != Instruction::Return(out)
        {
            return None;
        }
        Some(ReadyPackedEntry {
            origin: compare.source,
            dest: out,
            finish: Pc(function.end.0 - 2),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parser, semantic};

    const FUSED: &str =
        include_str!("../../../../../benchmarks/initium_ii/eager-fused-comparison.flx");

    #[test]
    fn startup_ready_comparison_checks_exact_published_donor_and_executable_window() {
        let syntax = parser::parse(FUSED).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_closed_data_islands(ir)
            .unwrap()
            .unwrap();
        let matches = image
            .functions
            .iter()
            .enumerate()
            .filter_map(|(i, fun)| {
                let owner = FunctionId(i as u32);
                image
                    .startup_ready_comparison(ir, owner, fun.start)
                    .map(|plan| (owner, fun.start, plan))
            })
            .collect::<Vec<_>>();
        let &[(owner, at, plan)] = matches.as_slice() else {
            panic!("exactly one eligible initializer");
        };
        assert!(image
            .startup_ready_comparison(ir, owner, Pc(at.0 + 1))
            .is_none());
        assert!(image
            .startup_ready_comparison(ir, FunctionId(u32::MAX), at)
            .is_none());
        let rhs = at.0 as usize + 8;
        let old = image.code[rhs].op.clone();
        let Instruction::Read {
            dest,
            binding: Binding::Lexical(symbol),
        } = old
        else {
            unreachable!()
        };
        let foreign = ir
            .program()
            .groups
            .iter()
            .flatten()
            .map(|def| def.symbol)
            .find(|&other| other != symbol)
            .unwrap();
        image.code[rhs].op = Instruction::Read {
            dest,
            binding: Binding::Lexical(foreign),
        };
        assert!(image.startup_ready_comparison(ir, owner, at).is_none());
        assert!(super::super::super::verify::module_with_closed_data(ir, &image).is_err());
        image.code[rhs].op = old;
        image.code[plan.finish.0 as usize].op = Instruction::Finish(dest);
        assert!(image.startup_ready_comparison(ir, owner, at).is_none());
        assert!(super::super::super::verify::module_with_closed_data(ir, &image).is_err());
    }

    #[test]
    fn startup_ready_comparison_does_not_fuse_distinct_published_arrays() {
        let source = FUSED.replace(
            "b := <= (-: a) a",
            "other := :r (form [8000n] (.. -4000z 3999z))\nb := <= (-: a) other",
        );
        let syntax = parser::parse(&source).unwrap();
        let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = ExecutableModule::admit_closed_data_islands(ir)
            .unwrap()
            .expect("ordinary ClosedData still owns distinct donors");
        assert!(image.functions.iter().enumerate().all(|(i, fun)| image
            .startup_ready_comparison(ir, FunctionId(i as u32), fun.start)
            .is_none()));
    }
}
