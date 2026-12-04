//! Closed replay-safe numerical bodies. The ordinary compiled layout is
//! independently admitted whether or not a runtime ready attempt succeeds.
use super::*;
use crate::hir::{KernelFamily, NativeKernelSite};

#[derive(Clone, Copy)]
pub(crate) struct ReadyPackedEntry {
    pub(crate) origin: ExprId,
    pub(crate) dest: Reg,
    pub(crate) finish: Pc,
}

/// Two or three authored kernels: an outer fork and one native stage at
/// either input. Every leaf is an already bound real-array formal. There is
/// no nested ready candidate or staged producer on this replay route.
pub(super) fn body(source: &HirProgram, origin: Origin, root: ExprId) -> bool {
    let Origin::Named { .. } = origin else {
        return false;
    };
    let Some(def) = origin.definition(source) else {
        return false;
    };
    if def.body != root
        || def.formals.is_empty()
        || def.formals.len() > 4
        || !def.scheme.vars.is_empty()
        || !def.scheme.constraints.is_empty()
        || !def.scheme.row_lacks.is_empty()
        || source.shape_contracts(def.symbol).is_some()
    {
        return false;
    }
    let Some((_, [left, right])) = kernel(source, root) else {
        return false;
    };
    let formal = |id: ExprId| {
        source.arena.get(id.0).is_some_and(|node| {
            node.ty.array_element() == Some(&Type::Prim(Prim::R))
                && matches!(node.kind, ExprKind::Load(symbol) if def.formals.contains(&symbol))
        })
    };
    let input = |id: ExprId| {
        if formal(id) {
            Some(false)
        } else {
            let (_, terms) = kernel(source, id)?;
            terms.iter().all(|&term| formal(term)).then_some(true)
        }
    };
    matches!((input(*left), input(*right)), (Some(a), Some(b)) if a || b)
}

pub(super) fn replay_site(
    source: &HirProgram,
    origin: Origin,
    root: ExprId,
    id: ExprId,
) -> Option<NativeKernelSite> {
    if !body(source, origin, root) {
        return None;
    }
    if id != root && !kernel(source, root)?.1.contains(&id) {
        return None;
    }
    let (operation, _) = kernel(source, id)?;
    Some(NativeKernelSite {
        origin: id,
        operation,
        family: KernelFamily::Dense,
    })
}

fn kernel(source: &HirProgram, id: ExprId) -> Option<(CoreOp, &[ExprId])> {
    let node = source.arena.get(id.0)?;
    let ExprKind::Call(Target::Builtin(op), terms) = &node.kind else {
        return None;
    };
    let (output, lift, arithmetic) = match (op, terms.as_slice()) {
        (CoreOp::Negate, [_]) => (Prim::R, LiftMode::LeftArray, true),
        (CoreOp::Add | CoreOp::Sub | CoreOp::Mul | CoreOp::Div, [_, _]) => {
            (Prim::R, LiftMode::ArrayPair, true)
        }
        (
            CoreOp::Equal | CoreOp::NotEqual | CoreOp::Lt | CoreOp::Le | CoreOp::Gt | CoreOp::Ge,
            [_, _],
        ) => (Prim::B, LiftMode::ArrayPair, false),
        _ => return None,
    };
    if node.ty.array_element() != Some(&Type::Prim(output))
        || node.callee_type.is_some()
        || node.table_schema.is_some()
        || node.lift_mode != Some(lift)
        || !terms.iter().all(|term| {
            term.0 < id.0 && source.node(*term).ty.array_element() == Some(&Type::Prim(Prim::R))
        })
    {
        return None;
    }
    let evidence = match &node.evidence {
        Some(Operation::Numeric { operator, result }) if arithmetic && result == &node.ty => {
            Some(operator)
        }
        Some(Operation::Builtin(operator)) if !arithmetic => Some(operator),
        None if !arithmetic => None,
        _ => return None,
    };
    if evidence.is_some_and(|op_name| {
        crate::builtins::lookup(op_name).and_then(|spec| spec.op) != Some(*op)
    }) {
        return None;
    }
    Some((*op, terms))
}

impl ExecutableModule {
    /// The executable verifier has already reconstructed every ordinary operand
    /// window from source. Recover just the exact root destination and its
    /// checked Finish from the immutable image. Never accept a jump target
    /// supplied by the numerical planner.
    pub(crate) fn ready_packed_entry(
        &self,
        source: &HirProgram,
        owner: FunctionId,
        entry: Pc,
    ) -> Option<ReadyPackedEntry> {
        let fun = self.functions.get(owner.0 as usize)?;
        if !self.islands || fun.start != entry {
            return None;
        }
        let [call, finish, returned] = self
            .code
            .get(fun.end.0.checked_sub(3)? as usize..fun.end.0 as usize)?
        else {
            return None;
        };
        let Instruction::Call {
            dest,
            site,
            resume: None,
        } = call.op
        else {
            return None;
        };
        let root = call.source;
        let Callee::Native(native) = self.sites.get(site.0 as usize)?.callee else {
            return None;
        };
        if !matches!(
            native.operation,
            CoreOp::Add
                | CoreOp::Sub
                | CoreOp::Mul
                | CoreOp::Div
                | CoreOp::Equal
                | CoreOp::NotEqual
                | CoreOp::Lt
                | CoreOp::Le
                | CoreOp::Gt
                | CoreOp::Ge
        ) || replay_site(source, fun.origin, root, root) != Some(native)
            || self.code.get(entry.0 as usize)?.source != root
            || self.code.get(entry.0 as usize)?.op != Instruction::Enter
            || finish.source != root
            || finish.op != Instruction::Finish(dest)
            || returned.source != root
            || returned.op != Instruction::Return(dest)
            || fun.registers.get(usize::from(dest.0)) != Some(&fun.result)
        {
            return None;
        }
        Some(ReadyPackedEntry {
            origin: root,
            dest,
            finish: Pc(fun.end.0 - 2),
        })
    }
}

/// Exact late suffix of an already verified action image. The producer has
/// completed, including the inner negation, before the middle call reaches
/// this site. No expression-entry instruction or producer is replayable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StagedNegate {
    pub(crate) held: Reg,
    pub(crate) middle: Reg,
    pub(crate) output: Reg,
    pub(crate) outer: ExprId,
    pub(crate) finish: Pc,
}

impl ExecutableModule {
    pub(crate) fn staged_negate_entry(
        &self,
        ir: ExecutionIr<'_>,
        owner: FunctionId,
        middle: Pc,
    ) -> Option<StagedNegate> {
        let fun = self.functions.get(owner.0 as usize)?;
        if !self.general_actions() || !matches!(fun.origin, Origin::ActionBody { .. }) {
            return None;
        }
        let first = middle.0.checked_sub(4)?;
        let end = middle.0.checked_add(4)?;
        if first < fun.start.0 || end > fun.end.0 {
            return None;
        }
        let call_at = |at: u32, operation: CoreOp| {
            let [call, finish] = self.code.get(at as usize..at as usize + 2)? else {
                return None;
            };
            let Instruction::Call {
                dest,
                site,
                resume: None,
            } = call.op
            else {
                return None;
            };
            let descriptor = self.sites.get(site.0 as usize)?;
            let Callee::Native(native) = descriptor.callee else {
                return None;
            };
            let expected = if operation == CoreOp::Negate {
                NativeKernelSite::admit_dense_negate(ir, call.source)?
            } else {
                NativeKernelSite::admit(ir, call.source)?
            };
            let node = ir.program().node(call.source);
            let checked = ir.kernel_call(call.source)?;
            let &[child] = checked.operands() else {
                return None;
            };
            if native != expected
                || native.operation != operation
                || descriptor.lift != checked.lift()
                || descriptor.evidence != node.evidence
                || descriptor.operands.len() != 1
                || finish.op != Instruction::Finish(dest)
                || finish.source != call.source
                || dest.0 < fun.arity
                || self.register_whole(owner, dest) != Some(&node.ty)
                || node.ty.array_element() != Some(&Type::Prim(Prim::R))
            {
                return None;
            }
            Some((call.source, dest, child, descriptor.operands.iter().next()?))
        };
        let (transpose, t, _, _) = call_at(first, CoreOp::Transpose)?;
        let (inner, i, child_i, arg_i) = call_at(first + 2, CoreOp::Negate)?;
        let (mid, m, child_m, arg_m) = call_at(middle.0, CoreOp::Negate)?;
        let (outer, o, child_o, arg_o) = call_at(middle.0 + 2, CoreOp::Negate)?;
        (child_i == transpose
            && arg_i == t
            && child_m == inner
            && arg_m == i
            && child_o == mid
            && arg_o == m
            && o.0.checked_add(1) == Some(m.0)
            && m.0.checked_add(1) == Some(i.0)
            && i.0.checked_add(1) == Some(t.0))
        .then_some(StagedNegate {
            held: i,
            middle: m,
            output: o,
            outer,
            finish: Pc(middle.0 + 3),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::{prepare, Mode};

    #[test]
    fn staged_negate_proof_refuses_foreign_owner_or_forged_suffix() {
        let source = include_str!("../../../../benchmarks/nucleus_ii/staged-once.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let i = ExecutableModule::admit_islands(ir).unwrap().unwrap();
        let startup = super::super::startup::VerifiedStartup::claim(ir, &i)
            .unwrap()
            .unwrap();
        let mut image = ExecutableModule::admit_composed_actions(ir, &startup)
            .unwrap()
            .unwrap();
        let (_, owner) = image.closed_root_action().unwrap();
        let function = &image.functions[owner.0 as usize];
        let (pc, staged) = (function.start.0..function.end.0)
            .find_map(|pc| {
                image
                    .staged_negate_entry(ir, owner, Pc(pc))
                    .map(|s| (Pc(pc), s))
            })
            .expect("the original fixture has one verified staged suffix");
        assert!(image
            .staged_negate_entry(ir, FunctionId(u32::MAX), pc)
            .is_none());
        let call = &image.code[pc.0 as usize].op;
        let Instruction::Call { site, .. } = call else {
            unreachable!()
        };
        let window = image.sites[site.0 as usize].operands;
        image.sites[site.0 as usize].operands =
            OperandWindow::new(usize::from(staged.output.0), 1).unwrap();
        assert!(image.staged_negate_entry(ir, owner, pc).is_none());
        image.sites[site.0 as usize].operands = window;
        image.code[staged.finish.0 as usize].op = Instruction::Finish(staged.middle);
        assert!(image.staged_negate_entry(ir, owner, pc).is_none());
    }

    #[test]
    fn vm_ready_packed_rejects_a_forged_window_or_finish() {
        let source = r#"
compare(a:array[r], b:array[r]):array[b] := <= (-: a) b
staged(a:array[r]):array[r] := -: -: a
opaque(a:array[r], b:array[r]):array[b] := <= (-: (staged a)) b
"#;
        let ast = crate::parser::parse(source).unwrap();
        let prepared = prepare(&ast, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::islands(ir).expect("verified ready-only fork");
        verify::module(ir, &image).unwrap();
        assert_eq!(
            image.functions.len(),
            1,
            "neither a staged chain nor opaque input"
        );
        let active = FunctionId(0);
        let begin = image.functions[0].start;
        let entry = image
            .ready_packed_entry(ir.program(), active, begin)
            .unwrap();
        assert!(image
            .ready_packed_entry(ir.program(), active, Pc(begin.0 + 1))
            .is_none());

        let call = &image.code[entry.finish.0 as usize - 1];
        let Instruction::Call { site, .. } = call.op else {
            panic!("ready root suffix must call its own native replay descriptor");
        };
        let site = site.0 as usize;
        let original_window = image.sites[site].operands;
        let first = usize::from(original_window.iter().next().unwrap().0);
        image.sites[site].operands = OperandWindow::new(first + 1, 2).unwrap();
        assert!(verify::module(ir, &image).is_err());
        image.sites[site].operands = original_window;

        let finish = entry.finish.0 as usize;
        image.code[finish].op = Instruction::Finish(Reg(0));
        assert!(verify::module(ir, &image).is_err());
        assert!(image
            .ready_packed_entry(ir.program(), active, begin)
            .is_none());
        image.code[finish].op = Instruction::Finish(entry.dest);
        verify::module(ir, &image).unwrap();
    }
}
