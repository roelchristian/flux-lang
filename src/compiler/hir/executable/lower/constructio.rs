use super::*;

impl Lower<'_> {
    pub(super) fn construct(&mut self, owner: ExprId, op: Construct) -> Option<()> {
        self.emit(owner, Instruction::Construct(op)).map(|_| ())
    }

    pub(super) fn emit_pipeline(
        &mut self,
        owner: ExprId,
        dest: Reg,
        locals: &HashMap<SymbolId, Reg>,
        registers: &mut Vec<Ty>,
        depth: usize,
    ) -> Option<()> {
        let node = self.source.node(owner);
        let (stages, reaches_tail) = pipeline_prefix(self.source, node)?;
        let mut previous = None;
        for (index, stage) in stages.iter().enumerate() {
            if let Some(symbol) = stage.input {
                let slots = self.source.lexical_slots()?;
                let layout = slots.entry(stage.expr)?;
                if block_slot(self.source, layout, symbol) != Some(0) {
                    return None;
                }
                self.construct(
                    owner,
                    Construct::OpenPipelineStage {
                        stage: u16::try_from(index).ok()?,
                        layout,
                        operand: previous?,
                    },
                )?;
            }
            if reaches_tail && index + 1 == stages.len() {
                self.emit(owner, Instruction::TailArm)?;
            }
            previous = Some(self.expr(stage.expr, locals, registers, depth + 1, None)?);
            if stage.input.is_some() {
                self.construct(owner, Construct::LeaveBlock)?;
            }
        }
        if node.ty != Type::Never {
            self.emit(
                owner,
                Instruction::Move {
                    dest,
                    source: previous?,
                },
            )?;
        }
        Some(())
    }

    pub(super) fn emit_block(
        &mut self,
        owner: ExprId,
        dest: Reg,
        locals: &HashMap<SymbolId, Reg>,
        registers: &mut Vec<Ty>,
        depth: usize,
    ) -> Option<bool> {
        let node = self.source.node(owner);
        let ExprKind::Block {
            suspended: false,
            steps,
            tail,
        } = &node.kind
        else {
            return None;
        };
        let layout = self.source.lexical_slots()?.block(owner)?;
        self.construct(owner, Construct::OpenBlock(layout))?;
        self.emit_steps(owner, steps, layout, locals, registers, depth)?;
        if let Some(tail) = *tail {
            if self.source.node(tail).ty != node.ty {
                return None;
            }
            self.construct(owner, Construct::TailBlock)?;
            let source = self.expr(tail, locals, registers, depth + 1, None)?;
            self.emit(owner, Instruction::Move { dest, source })?;
        } else {
            if node.ty != Type::Prim(Prim::Unit) {
                return None;
            }
            self.construct(owner, Construct::EmptyBlock(dest))?;
        }
        self.construct(owner, Construct::LeaveBlock)?;
        Some(tail.is_some())
    }

    pub(super) fn emit_steps(
        &mut self,
        owner: ExprId,
        steps: &[Step],
        layout: LayoutId,
        locals: &HashMap<SymbolId, Reg>,
        registers: &mut Vec<Ty>,
        depth: usize,
    ) -> Option<()> {
        // Callable shells exist before any authored initializer in this block.
        for (step, item) in steps.iter().enumerate() {
            if let Step::Define(def) = item {
                if !def.formals.is_empty() {
                    let slot = block_slot(self.source, layout, def.symbol)?;
                    self.construct(
                        owner,
                        Construct::InstallCallable {
                            step: u16::try_from(step).ok()?,
                            slot,
                        },
                    )?;
                }
            }
        }
        for item in steps {
            let (binding, body, span) = match item {
                Step::Define(def) if def.formals.is_empty() => {
                    (Some(def.symbol), def.body, def.span)
                }
                Step::Evaluate { binding, body } => (*binding, *body, self.source.node(*body).span),
                Step::Define(_) => continue,
            };
            let slot = match binding {
                Some(symbol) => {
                    let slot = block_slot(self.source, layout, symbol)?;
                    self.construct(owner, Construct::PrepareBinding { slot, span })?;
                    Some(slot)
                }
                None => None,
            };
            let operand = self.expr(body, locals, registers, depth + 1, None)?;
            self.construct(
                owner,
                match slot {
                    Some(slot) => Construct::PublishBinding {
                        slot,
                        operand,
                        span,
                    },
                    None => Construct::Discard(operand),
                },
            )?;
        }
        Some(())
    }

    pub(super) fn emit_abrupt_aggregate(
        &mut self,
        owner: ExprId,
        locals: &HashMap<SymbolId, Reg>,
        registers: &mut Vec<Ty>,
        depth: usize,
    ) -> Option<()> {
        let (kind, width, stages) = aggregate_stages(self.source.node(owner))?;
        // Reserve the authored extent before any operand, as for a normal
        // aggregate. The lexical failure edge releases the partial builder.
        self.construct(owner, Construct::Begin { kind, width })?;
        for (index, part, child) in stages {
            let operand = self.expr(child, locals, registers, depth + 1, None)?;
            if self.source.node(child).ty == Type::Never {
                return Some(());
            }
            self.construct(
                owner,
                Construct::Push {
                    index,
                    part,
                    operand,
                },
            )?;
        }
        None
    }

    pub(super) fn emit_aggregate(
        &mut self,
        owner: ExprId,
        dest: Reg,
        locals: &HashMap<SymbolId, Reg>,
        registers: &mut Vec<Ty>,
        depth: usize,
    ) -> Option<()> {
        let node = self.source.node(owner);
        let (kind, width) = match &node.kind {
            ExprKind::Sequence(items) => (Aggregate::Sequence, items.len()),
            ExprKind::Record(fields) => (Aggregate::Record, fields.len()),
            ExprKind::Dictionary(entries) => (Aggregate::Dictionary, entries.len()),
            _ => return None,
        };
        let width = u16::try_from(width).ok()?;
        self.construct(owner, Construct::Begin { kind, width })?;
        let mut push = |this: &mut Self, index: u16, part, child, expected: &Type| -> Option<()> {
            let actual = &this.source.node(child).ty;
            let owner_origin = this.active_owner.as_ref().map(|(origin, _, _)| *origin);
            if !kind.accepts_child(
                actual,
                expected,
                owner_origin,
                this.strict_action_claims || this.image.complete_callables,
            ) {
                return None;
            }
            let operand = this.expr(child, locals, registers, depth + 1, None)?;
            this.construct(
                owner,
                Construct::Push {
                    index,
                    part,
                    operand,
                },
            )
        };
        match (&node.kind, &node.ty) {
            (ExprKind::Sequence(items), Type::Seq(ty)) => {
                for (index, &child) in (0..width).zip(items) {
                    push(self, index, Part::Value, child, ty)?;
                }
            }
            (ExprKind::Record(fields), ty) => {
                let row = record_layout(self.source, ty)?;
                if row.tail.is_some() || fields.len() != row.fields.len() {
                    return None;
                }
                for (index, (label, child)) in (0..width).zip(fields) {
                    let (_, ty) = row
                        .fields
                        .iter()
                        .find(|(name, _)| name.as_str() == label.as_ref())?;
                    push(self, index, Part::Value, *child, ty)?;
                }
            }
            (ExprKind::Dictionary(entries), Type::Dict(kt, vt)) => {
                for (index, &(key, value)) in (0..width).zip(entries) {
                    push(self, index, Part::Key, key, kt)?;
                    push(self, index, Part::Value, value, vt)?;
                }
            }
            _ => return None,
        }
        self.construct(owner, Construct::Complete(dest))
    }

    pub(super) fn emit_variant(
        &mut self,
        owner: ExprId,
        dest: Reg,
        locals: &HashMap<SymbolId, Reg>,
        registers: &mut Vec<Ty>,
        depth: usize,
    ) -> Option<()> {
        let node = self.source.node(owner);
        let ExprKind::Call(Target::Constructor(constructor), args) = &node.kind else {
            return None;
        };
        if node.lift_mode.is_some() {
            return None;
        }
        let expected = constructor_fields(self.source, *constructor, &node.ty)?;
        if args.len() != expected.len() {
            return None;
        }
        let fields = OperandWindow::new(registers.len(), args.len())?;
        let checked = self.strict_action_claims || self.image.complete_callables;
        for (&arg, expected) in args.iter().zip(expected) {
            if !control_types_match(&self.source.node(arg).ty, &expected, checked) {
                return None;
            }
            registers.push(self.ty(&self.source.node(arg).ty, self.local_template(arg))?);
        }
        for (&arg, reg) in args.iter().zip(fields.iter()) {
            self.expr(arg, locals, registers, depth + 1, Some(reg))?;
        }
        self.construct(
            owner,
            Construct::Variant {
                dest,
                constructor: *constructor,
                fields,
            },
        )
    }
}
