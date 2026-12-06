use super::*;

impl<'a> Lower<'a> {
    pub(super) fn control_failure(&self, target: crate::hir::BoundaryId) -> Option<&'a Type> {
        let owner = self.source.node(*self.boundaries.last()?);
        let ExprKind::Fallible { boundary, .. } = &owner.kind else {
            return None;
        };
        let Type::Result(_, failure) = &owner.ty else {
            return None;
        };
        (*boundary == target).then_some(failure)
    }

    fn edge(&mut self, owner: ExprId, op: ControlEdge) -> Option<Pc> {
        self.emit(owner, Instruction::Control(op))
    }

    /// Match and recovery own operands, arm order and binding frames in the
    /// same activation. Unselected body instructions never enter expression
    /// scope. The shared runtime matcher only identifies the current arm.
    pub(super) fn emit_arms(
        &mut self,
        owner: ExprId,
        dest: Reg,
        locals: &HashMap<SymbolId, Reg>,
        registers: &mut Vec<Ty>,
        depth: usize,
    ) -> Option<()> {
        let node = self.source.node(owner);
        let checked = self.strict_action_claims || self.image.complete_callables;
        let (scrutinee, bodies, recover): (_, Vec<_>, _) = match &node.kind {
            ExprKind::Match { value, arms } => {
                (*value, arms.iter().map(|arm| arm.body).collect(), false)
            }
            ExprKind::Recover { result, arms } => {
                let Type::Result(ok, _) = &self.source.node(*result).ty else {
                    return None;
                };
                if !control_types_match(ok, &node.ty, checked) {
                    return None;
                }
                (*result, arms.iter().map(|arm| arm.body).collect(), true)
            }
            _ => return None,
        };
        let value = self.expr(scrutinee, locals, registers, depth + 1, None)?;
        let success = if recover {
            Some(self.edge(
                owner,
                ControlEdge::UnwrapSuccess {
                    value,
                    dest,
                    join: Pc(0),
                },
            )?)
        } else {
            None
        };
        let mut joins = Vec::with_capacity(bodies.len());
        for (index, body) in bodies.into_iter().enumerate() {
            if !control_arm_matches(&self.source.node(body).ty, &node.ty, checked) {
                return None;
            }
            let index = u16::try_from(index).ok()?;
            let branch = self.edge(
                owner,
                ControlEdge::Arm {
                    index,
                    value,
                    next: Pc(0),
                },
            )?;
            let result = self.expr(body, locals, registers, depth + 1, None)?;
            self.emit(
                owner,
                Instruction::Move {
                    dest,
                    source: result,
                },
            )?;
            self.construct(owner, Construct::LeaveBlock)?;
            joins.push(self.emit(owner, Instruction::Jump(Pc(0)))?);
            let next = self.pc();
            self.image.code[branch.0 as usize].op =
                Instruction::Control(ControlEdge::Arm { index, value, next });
        }
        self.edge(owner, ControlEdge::Exhausted)?;
        let join = self.pc();
        for branch in joins {
            self.image.code[branch.0 as usize].op = Instruction::Jump(join);
        }
        if let Some(success) = success {
            self.image.code[success.0 as usize].op =
                Instruction::Control(ControlEdge::UnwrapSuccess { value, dest, join });
        }
        Some(())
    }

    pub(super) fn emit_fallible(
        &mut self,
        owner: ExprId,
        dest: Reg,
        locals: &HashMap<SymbolId, Reg>,
        registers: &mut Vec<Ty>,
        depth: usize,
    ) -> Option<()> {
        let node = self.source.node(owner);
        let checked = self.strict_action_claims || self.image.complete_callables;
        let ExprKind::Fallible { steps, tail, .. } = &node.kind else {
            return None;
        };
        let Type::Result(ok, _) = &node.ty else {
            return None;
        };
        let layout = self.source.lexical_slots()?.block(owner)?;
        let floor = Reg(u16::try_from(registers.len()).ok()?);
        let open = self.edge(
            owner,
            ControlEdge::Open {
                layout,
                dest,
                join: Pc(0),
                floor,
            },
        )?;
        self.boundaries.push(owner);
        let value = (|| {
            self.emit_steps(owner, steps, layout, locals, registers, depth)?;
            if let Some(tail) = tail {
                if !control_arm_matches(&self.source.node(*tail).ty, ok, checked) {
                    return None;
                }
                self.expr(*tail, locals, registers, depth + 1, None)
            } else {
                if **ok != Type::Prim(Prim::Unit) {
                    return None;
                }
                let empty = Reg(u16::try_from(registers.len()).ok()?);
                registers.push(scalar(ok)?);
                self.construct(owner, Construct::EmptyBlock(empty))?;
                Some(empty)
            }
        })();
        self.boundaries.pop();
        let value = value?;
        self.edge(owner, ControlEdge::Success { value, dest })?;
        let join = self.pc();
        self.image.code[open.0 as usize].op = Instruction::Control(ControlEdge::Open {
            layout,
            dest,
            join,
            floor,
        });
        Some(())
    }
}
