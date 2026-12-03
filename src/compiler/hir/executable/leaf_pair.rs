//! Independent local proof for one test-only dispatcher experiment.
use super::{ExecutableModule, FunctionId, Instruction, Located, Pc, Reg};

impl ExecutableModule {
    /// The caller has just executed the original Constant, and `finish` is
    /// its fall-through PC in an independently verified, immutable image.
    /// Leave both instructions in the image, including any incoming edges.
    pub(crate) fn literal_finish(&self, owner: FunctionId, finish: Pc) -> Option<(&Located, Reg)> {
        let producer = finish.0.checked_sub(1)?;
        let function = self.functions.get(owner.0 as usize)?;
        if producer < function.start.0 || finish.0 >= function.end.0 {
            return None;
        }
        let put = self.code.get(producer as usize)?;
        let end = self.code.get(finish.0 as usize)?;
        match (&put.op, &end.op) {
            (Instruction::Constant { dest, .. }, Instruction::Finish(reg))
                if dest == reg && put.source == end.source =>
            {
                Some((end, *reg))
            }
            _ => None,
        }
    }
}

#[test]
fn leaf_pair_proof_rejects_register_provenance_pc_and_owner_mutations() {
    use super::{lower, verify, ExprId};
    use crate::semantic::{prepare, Mode};

    let program = crate::parser::parse("x := 3z\ny := 4z\n").unwrap();
    let checked = prepare(&program, Mode::Script).unwrap();
    let mut code = lower::module(checked.execution_ir()).unwrap();
    verify::module(checked.execution_ir(), &code).unwrap();

    let owner = FunctionId(0);
    let finish = Pc(code.functions[0].start.0 + 2);
    let index = finish.0 as usize;
    let (valid, dest) = code.literal_finish(owner, finish).unwrap();
    let valid = valid.clone();
    assert!(code.literal_finish(FunctionId(1), finish).is_none());
    assert!(code.literal_finish(owner, Pc(0)).is_none());
    assert!(code.literal_finish(owner, Pc(u32::MAX)).is_none());
    assert!(code.literal_finish(owner, Pc(finish.0 + 1)).is_none());

    code.code[index].op = Instruction::Finish(Reg(dest.0 ^ 1));
    assert!(code.literal_finish(owner, finish).is_none());
    code.code[index] = valid.clone();
    code.code[index].source = ExprId(valid.source.0 ^ 1);
    assert!(code.literal_finish(owner, finish).is_none());
    code.code[index] = valid;
    code.code[index - 1].op = Instruction::Jump(finish);
    assert!(code.literal_finish(owner, finish).is_none());
    // Mutated images are only predicate inputs; never execute or admit them.
}
