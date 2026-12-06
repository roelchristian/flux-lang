use super::*;

impl<'a> Verify<'a> {
    pub(super) fn control_failure(
        &self,
        frame: &Frame<'_>,
        target: crate::hir::BoundaryId,
        at: Span,
    ) -> Result<&'a Type, Error> {
        let invalid = || diagnose(at, "transfer lacks its nearest executable boundary");
        let owner = self
            .source
            .node(*frame.boundaries.last().ok_or_else(invalid)?);
        let ExprKind::Fallible { boundary, .. } = &owner.kind else {
            return Err(invalid());
        };
        let Type::Result(_, failure) = &owner.ty else {
            return Err(invalid());
        };
        if *boundary != target {
            return Err(invalid());
        }
        Ok(failure)
    }

    pub(super) fn verify_arms(
        &mut self,
        owner: ExprId,
        dest: Reg,
        frame: &mut Frame<'_>,
        depth: usize,
    ) -> Result<(), Error> {
        let node = self.source.node(owner);
        let invalid = |message| diagnose(node.span, message);
        let checked = self.strict_action_claims || self.image.complete_callables;
        let (scrutinee, bodies, recover): (_, Vec<_>, _) = match &node.kind {
            ExprKind::Match { value, arms } => {
                (*value, arms.iter().map(|arm| arm.body).collect(), false)
            }
            ExprKind::Recover { result, arms } => {
                let Type::Result(ok, _) = &self.source.node(*result).ty else {
                    return Err(invalid("recovery scrutinee is not Result"));
                };
                if !control_types_match(ok, &node.ty, checked) {
                    return Err(invalid("recovery success type mismatch"));
                }
                (*result, arms.iter().map(|arm| arm.body).collect(), true)
            }
            _ => return Err(invalid("foreign branch owner")),
        };
        let value = self.expression(scrutinee, frame, depth + 1, None)?;
        let mut joins = Vec::new();
        if recover {
            let Instruction::Control(ControlEdge::UnwrapSuccess {
                value: checked_value,
                dest: checked_dest,
                join,
            }) = *self.take(owner, frame)?
            else {
                return Err(invalid("missing checked recovery success edge"));
            };
            if (checked_value, checked_dest) != (value, dest) {
                return Err(invalid("foreign recovery operand or destination"));
            }
            joins.push(join);
        }
        for (index, body) in bodies.into_iter().enumerate() {
            if !control_arm_matches(&self.source.node(body).ty, &node.ty, checked)
                || index > u16::MAX as usize
            {
                return Err(invalid("branch body type or extent mismatch"));
            }
            let Instruction::Control(ControlEdge::Arm {
                index: arm,
                value: input,
                next,
            }) = *self.take(owner, frame)?
            else {
                return Err(invalid("missing ordered branch edge"));
            };
            if usize::from(arm) != index || input != value {
                return Err(invalid("foreign arm index or scrutinee register"));
            }
            let result = self.expression(body, frame, depth + 1, None)?;
            self.expect(
                owner,
                frame,
                Instruction::Move {
                    dest,
                    source: result,
                },
            )?;
            self.construct(owner, frame, Construct::LeaveBlock)?;
            let Instruction::Jump(join) = *self.take(owner, frame)? else {
                return Err(invalid("missing branch end"));
            };
            joins.push(join);
            if next.0 as usize != self.pc {
                return Err(invalid(
                    "arm failure must select the exact next authored arm",
                ));
            }
        }
        self.expect(owner, frame, Instruction::Control(ControlEdge::Exhausted))?;
        if joins.iter().any(|join| join.0 as usize != self.pc) {
            return Err(invalid("branch success must reach the exact result merge"));
        }
        Ok(())
    }

    pub(super) fn verify_fallible(
        &mut self,
        owner: ExprId,
        dest: Reg,
        frame: &mut Frame<'_>,
        depth: usize,
    ) -> Result<(), Error> {
        let node = self.source.node(owner);
        let invalid = |message| diagnose(node.span, message);
        let checked = self.strict_action_claims || self.image.complete_callables;
        let ExprKind::Fallible { steps, tail, .. } = &node.kind else {
            return Err(invalid("foreign lexical boundary owner"));
        };
        let Type::Result(ok, _) = &node.ty else {
            return Err(invalid("fallible result is not Result"));
        };
        let expected_layout = self
            .source
            .lexical_slots()
            .and_then(|slots| slots.block(owner))
            .ok_or_else(|| invalid("boundary lacks a lexical layout"))?;
        let Instruction::Control(ControlEdge::Open {
            layout,
            dest: target,
            join,
            floor,
        }) = *self.take(owner, frame)?
        else {
            return Err(invalid("missing lexical boundary edge"));
        };
        if layout != expected_layout
            || target != dest
            || usize::from(floor.0) != frame.next_register
        {
            return Err(invalid("boundary frame, result or register floor mismatch"));
        }
        frame.boundaries.push(owner);
        self.verify_steps(owner, steps, layout, frame, depth)?;
        let value = if let Some(tail) = tail {
            if !control_arm_matches(&self.source.node(*tail).ty, ok, checked) {
                return Err(invalid("boundary success type mismatch"));
            }
            self.expression(*tail, frame, depth + 1, None)?
        } else {
            let reg = Reg(u16::try_from(frame.next_register)
                .map_err(|_| invalid("empty boundary register overflow"))?);
            if **ok != Type::Prim(Prim::Unit)
                || frame.info.registers.get(frame.next_register) != scalar(ok).as_ref()
            {
                return Err(invalid("empty boundary has non-unit success type"));
            }
            frame.next_register += 1;
            self.construct(owner, frame, Construct::EmptyBlock(reg))?;
            reg
        };
        frame.boundaries.pop();
        self.expect(
            owner,
            frame,
            Instruction::Control(ControlEdge::Success { value, dest }),
        )?;
        if join.0 as usize != self.pc {
            return Err(invalid("lexical escape targets a foreign merge"));
        }
        Ok(())
    }
}
