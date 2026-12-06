use super::*;

impl Verify<'_> {
    pub(super) fn construct(
        &mut self,
        owner: ExprId,
        frame: &Frame<'_>,
        op: Construct,
    ) -> Result<(), Error> {
        self.expect(owner, frame, Instruction::Construct(op))
    }

    pub(super) fn verify_pipeline(
        &mut self,
        owner: ExprId,
        dest: Reg,
        frame: &mut Frame<'_>,
        depth: usize,
    ) -> Result<(), Error> {
        let node = self.source.node(owner);
        let invalid = |message| diagnose(node.span, message);
        let (stages, reaches_tail) = pipeline_prefix(self.source, node)
            .ok_or_else(|| invalid("pipeline result differs from its reached final stage"))?;
        let mut previous = None;
        for (index, stage) in stages.iter().enumerate() {
            if let Some(symbol) = stage.input {
                let layout = self
                    .source
                    .lexical_slots()
                    .and_then(|slots| slots.entry(stage.expr))
                    .filter(|layout| block_slot(self.source, *layout, symbol) == Some(0))
                    .ok_or_else(|| invalid("pipeline stage lacks its checked input slot"))?;
                self.construct(
                    owner,
                    frame,
                    Construct::OpenPipelineStage {
                        stage: u16::try_from(index)
                            .map_err(|_| invalid("pipeline stage index overflow"))?,
                        layout,
                        operand: previous
                            .ok_or_else(|| invalid("pipeline stage lacks an input value"))?,
                    },
                )?;
            }
            if reaches_tail && index + 1 == stages.len() {
                self.expect(owner, frame, Instruction::TailArm)?;
            }
            previous = Some(self.expression(stage.expr, frame, depth + 1, None)?);
            if stage.input.is_some() {
                self.construct(owner, frame, Construct::LeaveBlock)?;
            }
        }
        if node.ty != Type::Never {
            self.expect(
                owner,
                frame,
                Instruction::Move {
                    dest,
                    source: previous.ok_or_else(|| invalid("pipeline has no result"))?,
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn verify_block(
        &mut self,
        owner: ExprId,
        dest: Reg,
        frame: &mut Frame<'_>,
        depth: usize,
    ) -> Result<bool, Error> {
        let node = self.source.node(owner);
        let invalid = |message| diagnose(node.span, message);
        let ExprKind::Block {
            suspended: false,
            steps,
            tail,
        } = &node.kind
        else {
            return Err(invalid("construction owner is not an ordinary block"));
        };
        let layout = self
            .source
            .lexical_slots()
            .and_then(|slots| slots.block(owner))
            .ok_or_else(|| invalid("ordinary block lacks admitted lexical layout"))?;
        self.construct(owner, frame, Construct::OpenBlock(layout))?;
        self.verify_steps(owner, steps, layout, frame, depth)?;
        let replaced = match *tail {
            Some(tail) => {
                if self.source.node(tail).ty != node.ty {
                    return Err(invalid("block tail type differs from block result"));
                }
                self.construct(owner, frame, Construct::TailBlock)?;
                let source = self.expression(tail, frame, depth + 1, None)?;
                self.expect(owner, frame, Instruction::Move { dest, source })?;
                true
            }
            None => {
                if node.ty != Type::Prim(Prim::Unit) {
                    return Err(invalid("empty block result is not unit"));
                }
                self.construct(owner, frame, Construct::EmptyBlock(dest))?;
                false
            }
        };
        self.construct(owner, frame, Construct::LeaveBlock)?;
        Ok(replaced)
    }

    pub(super) fn verify_steps(
        &mut self,
        owner: ExprId,
        steps: &[Step],
        layout: LayoutId,
        frame: &mut Frame<'_>,
        depth: usize,
    ) -> Result<(), Error> {
        let invalid = |message| diagnose(self.source.node(owner).span, message);
        let slot = |symbol| {
            block_slot(self.source, layout, symbol)
                .ok_or_else(|| invalid("ordinary block binding has a foreign slot"))
        };
        for (index, step) in steps.iter().enumerate() {
            if let Step::Define(def) = step {
                if !def.formals.is_empty() {
                    self.construct(
                        owner,
                        frame,
                        Construct::InstallCallable {
                            step: u16::try_from(index)
                                .map_err(|_| invalid("block step index overflow"))?,
                            slot: slot(def.symbol)?,
                        },
                    )?;
                }
            }
        }
        for step in steps {
            let (binding, body, span) = match step {
                Step::Define(def) if def.formals.is_empty() => {
                    (Some(def.symbol), def.body, def.span)
                }
                Step::Evaluate { binding, body } => (*binding, *body, self.source.node(*body).span),
                Step::Define(_) => continue,
            };
            let target = binding.map(slot).transpose()?;
            if let Some(slot) = target {
                self.construct(owner, frame, Construct::PrepareBinding { slot, span })?;
            }
            let operand = self.expression(body, frame, depth + 1, None)?;
            if let Some(slot) = target {
                self.construct(
                    owner,
                    frame,
                    Construct::PublishBinding {
                        slot,
                        operand,
                        span,
                    },
                )?;
            } else {
                self.construct(owner, frame, Construct::Discard(operand))?;
            }
        }
        Ok(())
    }

    pub(super) fn verify_abrupt_aggregate(
        &mut self,
        owner: ExprId,
        frame: &mut Frame<'_>,
        depth: usize,
    ) -> Result<(), Error> {
        let node = self.source.node(owner);
        let (kind, width, stages) = aggregate_stages(node)
            .ok_or_else(|| diagnose(node.span, "invalid non-returning aggregate"))?;
        self.construct(owner, frame, Construct::Begin { kind, width })?;
        for (index, part, child) in stages {
            let operand = self.expression(child, frame, depth + 1, None)?;
            if self.source.node(child).ty == Type::Never {
                return Ok(());
            }
            self.construct(
                owner,
                frame,
                Construct::Push {
                    index,
                    part,
                    operand,
                },
            )?;
        }
        Err(diagnose(
            node.span,
            "non-returning aggregate lacks a lexical exit",
        ))
    }

    pub(super) fn verify_aggregate(
        &mut self,
        owner: ExprId,
        dest: Reg,
        frame: &mut Frame<'_>,
        depth: usize,
    ) -> Result<(), Error> {
        let node = self.source.node(owner);
        let invalid = |message| diagnose(node.span, message);
        let (kind, count) = match (&node.kind, &node.ty) {
            (ExprKind::Sequence(items), Type::Seq(_)) => (Aggregate::Sequence, items.len()),
            (ExprKind::Record(fields), _) => (Aggregate::Record, fields.len()),
            (ExprKind::Dictionary(entries), Type::Dict(..)) => {
                (Aggregate::Dictionary, entries.len())
            }
            _ => {
                return Err(invalid(
                    "invalid checked aggregate type or construction owner",
                ))
            }
        };
        let width = u16::try_from(count).map_err(|_| invalid("aggregate stage count overflow"))?;
        self.construct(owner, frame, Construct::Begin { kind, width })?;
        let mut check = |this: &mut Self, index: u16, part, child, expected: &Type| {
            let actual = &this.source.node(child).ty;
            if !kind.accepts_child(
                actual,
                expected,
                Some(frame.owner.origin),
                this.strict_action_claims || this.image.complete_callables,
            ) {
                return Err(invalid("aggregate child type mismatch"));
            }
            let operand = this.expression(child, frame, depth + 1, None)?;
            this.construct(
                owner,
                frame,
                Construct::Push {
                    index,
                    part,
                    operand,
                },
            )
        };
        match (&node.kind, &node.ty) {
            (ExprKind::Sequence(items), Type::Seq(expected)) => {
                for (index, &item) in (0..width).zip(items) {
                    check(self, index, Part::Value, item, expected)?;
                }
            }
            (ExprKind::Record(fields), ty) => {
                let row = record_layout(self.source, ty)
                    .filter(|row| row.tail.is_none() && fields.len() == row.fields.len())
                    .ok_or_else(|| invalid("invalid checked record layout"))?;
                // HIR stores fields in authored order, while its row may be
                // canonicalized. Match each field's identity, not its offset.
                for (index, (label, child)) in (0..width).zip(fields) {
                    let (_, expected) = row
                        .fields
                        .iter()
                        .find(|(field, _)| field.as_str() == label.as_ref())
                        .ok_or_else(|| invalid("record field is absent from the checked row"))?;
                    check(self, index, Part::Value, *child, expected)?;
                }
            }
            (ExprKind::Dictionary(items), Type::Dict(expected_key, expected_value)) => {
                for (index, &(key, value)) in (0..width).zip(items) {
                    check(self, index, Part::Key, key, expected_key)?;
                    check(self, index, Part::Value, value, expected_value)?;
                }
            }
            _ => unreachable!("aggregate domain checked above"),
        }
        self.construct(owner, frame, Construct::Complete(dest))
    }

    pub(super) fn verify_variant(
        &mut self,
        owner: ExprId,
        dest: Reg,
        frame: &mut Frame<'_>,
        depth: usize,
    ) -> Result<(), Error> {
        let node = self.source.node(owner);
        let invalid = |message| diagnose(node.span, message);
        let ExprKind::Call(Target::Constructor(constructor), args) = &node.kind else {
            return Err(invalid("expected exact authored variant"));
        };
        let expected = constructor_fields(self.source, *constructor, &node.ty)
            .ok_or_else(|| invalid("variant belongs to a foreign nominal instance"))?;
        if args.len() != expected.len() || node.lift_mode.is_some() {
            return Err(invalid(
                "variant instruction payload extent or lift differs",
            ));
        }
        let fields = OperandWindow::new(frame.next_register, args.len())
            .ok_or_else(|| invalid("variant operand registers overflow"))?;
        let checked = self.strict_action_claims || self.image.complete_callables;
        for (&arg, expected) in args.iter().zip(expected) {
            if !control_types_match(&self.source.node(arg).ty, &expected, checked) {
                return Err(invalid("variant payload type mismatch"));
            }
        }
        frame.next_register += args.len();
        for (&arg, reg) in args.iter().zip(fields.iter()) {
            self.expression(arg, frame, depth + 1, Some(reg))?;
        }
        self.construct(
            owner,
            frame,
            Construct::Variant {
                dest,
                constructor: *constructor,
                fields,
            },
        )
    }
}
