use super::super::dictionary::DictionaryBuilder;
use super::*;
use crate::{
    hir::{
        executable::{Aggregate, Construct, Part},
        Step,
    },
    hir_eval::{resources, value::record::RecordBuilder},
};

/// Keep the pre-existing scalar machine compact. Ordinary VM code neither
/// allocates this state nor touches the aggregate buffers.
pub(super) struct Construction {
    pub(super) blocks: TrackedVec<BlockLease>,
    aggregates: TrackedVec<PendingAggregate>,
    _memory: resources::MemoryReservation,
}

pub(super) struct BlockLease {
    pub(super) activation: usize,
    pub(super) owner: ExprId,
    pub(super) parent_env: usize,
    pub(super) boundary: Option<Box<super::exceptio::BoundaryLease>>,
}

enum Buffer {
    Sequence(ValueBuilder<V>),
    Record(RecordBuilder),
    Dictionary(DictionaryBuilder),
}

/// The register base is unique among live activation windows. Include the
/// authored owner, ordinal and phase rather than keying by depth alone.
struct PendingAggregate {
    activation: usize,
    owner: ExprId,
    count: u16,
    next: u16,
    need_key: bool,
    buffer: Buffer,
}

impl Machine<'_> {
    pub(super) fn construction(&mut self, span: Span) -> R<&mut Construction> {
        if self.construction.is_none() {
            let memory =
                resources::reserve_for::<Construction>(1).map_err(|why| error(span, why))?;
            self.construction = Some(Box::new(Construction {
                blocks: TrackedVec::new(),
                aggregates: TrackedVec::new(),
                _memory: memory,
            }));
        }
        Ok(self
            .construction
            .as_deref_mut()
            .expect("allocated construction state"))
    }

    pub(super) fn current_block(&mut self, owner: ExprId, span: Span) -> R<&mut BlockLease> {
        let activation = self.active.base;
        self.construction
            .as_deref_mut()
            .and_then(|state| state.blocks.last_mut())
            .filter(|b| b.activation == activation && b.owner == owner)
            .ok_or_else(|| invariant(span, "verified block lacks the active lexical lease"))
    }

    pub(super) fn aggregate_height(&self) -> usize {
        self.construction
            .as_deref()
            .map_or(0, |state| state.aggregates.len())
    }

    pub(super) fn unwind_aggregates(&mut self, height: usize) {
        if let Some(state) = &mut self.construction {
            state.aggregates.truncate(height);
        }
    }

    fn staged_block(&mut self, owner: ExprId, span: Span) -> R<()> {
        if self.image.code.functions[self.active.function.0 as usize].origin
            == (Origin::ActionBody { scope: owner })
        {
            // The force lease already admitted the fresh block frame.
            Ok(())
        } else {
            self.current_block(owner, span).map(drop)
        }
    }

    pub(super) fn relinquish_tail_blocks(&mut self, span: Span) -> R<()> {
        let Some(state) = &mut self.construction else {
            return Ok(());
        };
        if state
            .aggregates
            .last()
            .is_some_and(|agg| agg.activation == self.active.base)
        {
            return Err(invariant(
                span,
                "tail transfer would abandon a pending aggregate",
            ));
        }
        // The new activation inherits the evaluation mark and the existing
        // frame-retention rules. Only dead register-machine leases go away.
        while state
            .blocks
            .last()
            .is_some_and(|block| block.activation == self.active.base)
        {
            if state
                .blocks
                .last()
                .is_some_and(|block| block.boundary.is_some())
            {
                return Err(invariant(
                    span,
                    "tail transfer would abandon a fallible boundary",
                ));
            }
            state.blocks.pop();
        }
        Ok(())
    }

    pub(super) fn construction_is_settled(&self) -> bool {
        self.construction.as_deref().is_none_or(|state| {
            state
                .blocks
                .last()
                .is_none_or(|b| b.activation != self.active.base)
                && state
                    .aggregates
                    .last()
                    .is_none_or(|a| a.activation != self.active.base)
        })
    }

    fn open_lexical_scope(&mut self, owner: ExprId, env: usize, span: Span) -> R<()> {
        let lease = BlockLease {
            activation: self.active.base,
            owner,
            parent_env: self.active.env,
            boundary: None,
        };
        self.construction(span)?
            .blocks
            .try_push(lease)
            .map_err(|why| error(span, why))?;
        self.active.env = env;
        Ok(())
    }

    #[inline(never)]
    pub(super) fn construct(
        &mut self,
        eval: &mut Eval<'_>,
        owner: ExprId,
        op: Construct,
        span: Span,
    ) -> R<()> {
        match op {
            Construct::OpenBlock(layout) => {
                if eval.block_layout(owner, span)? != layout {
                    return Err(invariant(span, "verified block layout differs"));
                }
                let env =
                    eval.block_frame(owner, super::LexicalEnv::Linked(self.active.env), span)?;
                self.open_lexical_scope(owner, env, span)?;
                eval.record(Event::VmOrdinaryBlock);
            }
            Construct::OpenPipelineStage {
                stage,
                layout,
                operand,
            } => {
                let invalid = || invariant(span, "verified pipeline stage lacks its input");
                let ExprKind::Pipeline(stages) = &eval.p.node(owner).kind else {
                    return Err(invalid());
                };
                let stage = stages.get(usize::from(stage)).ok_or_else(invalid)?;
                let input = stage.input.ok_or_else(invalid)?;
                if eval.entry_layout(stage.expr, span)? != layout {
                    return Err(invariant(span, "verified pipeline stage layout differs"));
                }
                let value = self.take(operand, span)?;
                let env = eval.frame(self.active.env, layout, span)?;
                eval.put(env, input, value, span)?;
                self.open_lexical_scope(owner, env, span)?;
            }
            Construct::InstallCallable { step, slot } => {
                self.staged_block(owner, span)?;
                let steps = match &eval.p.node(owner).kind {
                    ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } => steps,
                    _ => return Err(invariant(span, "verified shell lacks a lexical block")),
                };
                let Some(Step::Define(def)) = steps.get(usize::from(step)) else {
                    return Err(invariant(
                        span,
                        "verified shell lacks an authored declaration",
                    ));
                };
                if eval.binding_index(self.active.env, def.symbol, def.span)? != usize::from(slot) {
                    return Err(invariant(def.span, "verified shell binding slot differs"));
                }
                eval.define_fun(def, self.active.env)?;
            }
            Construct::PrepareBinding { slot, span: at } => {
                self.staged_block(owner, span)?;
                eval.prepare_slot(self.active.env, usize::from(slot), at)?;
            }
            Construct::PublishBinding {
                slot,
                operand,
                span: at,
            } => {
                self.staged_block(owner, span)?;
                let value = self.take(operand, at)?;
                eval.put_slot(self.active.env, usize::from(slot), value, at)?;
                eval.record(Event::VmOrdinaryBinding);
            }
            Construct::Discard(source) => {
                self.staged_block(owner, span)?;
                drop(self.take(source, span)?);
            }
            Construct::TailBlock => {
                self.current_block(owner, span)?;
                self.entering_mark = Some(self.exit_expression(eval, span)?.mark);
            }
            Construct::LeaveBlock => {
                let parent = self.current_block(owner, span)?.parent_env;
                self.construction
                    .as_deref_mut()
                    .expect("checked block state")
                    .blocks
                    .pop();
                self.active.env = parent;
            }
            Construct::EmptyBlock(dest) => {
                self.staged_block(owner, span)?;
                self.put(dest, V::Unit, span)?;
            }
            Construct::Begin { kind, width } => {
                let count = usize::from(width);
                let buffer = match kind {
                    Aggregate::Sequence => {
                        if count > resources::limits().max_elements {
                            return Err(error(span, "sequence exceeds the collection limit"));
                        }
                        Buffer::Sequence(
                            ValueBuilder::try_slots(count).map_err(|why| error(span, why))?,
                        )
                    }
                    Aggregate::Record => {
                        let ExprKind::Record(fields) = &eval.p.node(owner).kind else {
                            return Err(invariant(span, "verified record lacks authored labels"));
                        };
                        Buffer::Record(RecordBuilder::begin(
                            count,
                            fields.iter().map(|(label, _)| label.as_ref()),
                            |why| error(span, why),
                        )?)
                    }
                    Aggregate::Dictionary => {
                        Buffer::Dictionary(DictionaryBuilder::begin(count, span)?)
                    }
                };
                let activation = self.active.base;
                self.construction(span)?
                    .aggregates
                    .try_push(PendingAggregate {
                        activation,
                        owner,
                        count: width,
                        next: 0,
                        need_key: kind == Aggregate::Dictionary,
                        buffer,
                    })
                    .map_err(|why| error(span, why))?;
            }
            Construct::Push {
                index,
                part,
                operand,
            } => {
                let value = self.take(operand, span)?;
                let activation = self.active.base;
                let pending = self
                    .construction
                    .as_deref_mut()
                    .and_then(|state| state.aggregates.last_mut())
                    .filter(|p| {
                        p.activation == activation
                            && p.owner == owner
                            && p.next == index
                            && p.next < p.count
                    })
                    .ok_or_else(|| {
                        invariant(
                            span,
                            "verified aggregate has a foreign stage owner or index",
                        )
                    })?;
                if pending.need_key != (part == Part::Key) {
                    return Err(invariant(
                        span,
                        "verified aggregate key/value phase differs",
                    ));
                }
                match (&mut pending.buffer, part) {
                    (Buffer::Sequence(builder), Part::Value) => {
                        builder.push(Ok(value), |why| error(span, why))?;
                    }
                    (Buffer::Record(builder), Part::Value) => {
                        builder.push(Ok(value), |why| error(span, why))?;
                    }
                    (Buffer::Dictionary(builder), Part::Key) => {
                        let ExprKind::Dictionary(pairs) = &eval.p.node(owner).kind else {
                            return Err(invariant(span, "verified dictionary lacks authored keys"));
                        };
                        let at = eval.p.node(pairs[usize::from(index)].0).span;
                        builder.accept_key(eval, value, at)?;
                        pending.need_key = false;
                    }
                    (Buffer::Dictionary(builder), Part::Value) => {
                        builder.accept_value(value)?;
                        pending.need_key = true;
                    }
                    _ => return Err(invariant(span, "verified aggregate kind differs")),
                }
                if part == Part::Value {
                    pending.next += 1;
                }
            }
            Construct::Complete(dest) => {
                let activation = self.active.base;
                let pending = self
                    .construction
                    .as_deref_mut()
                    .and_then(|state| state.aggregates.pop())
                    .filter(|p| p.activation == activation && p.owner == owner && p.next == p.count)
                    .ok_or_else(|| {
                        invariant(
                            span,
                            "verified aggregate result has incomplete or foreign stages",
                        )
                    })?;
                let (value, event) = match pending.buffer {
                    Buffer::Sequence(builder) => (
                        V::Sequence(builder.finish().map_err(|why| error(span, why))?),
                        Event::VmSequenceConstruction,
                    ),
                    Buffer::Record(builder) => (
                        V::Record(builder.finish(|why| error(span, why))?),
                        Event::VmRecordConstruction,
                    ),
                    Buffer::Dictionary(builder) => {
                        (builder.finish()?, Event::VmDictionaryConstruction)
                    }
                };
                self.put(dest, value, span)?;
                eval.record(event);
            }
            Construct::Variant {
                dest,
                constructor,
                fields,
            } => {
                // Unlike builders, a nominal value allocates only after all
                // its payload expressions were checked in authored order.
                let mut payload = Vec::with_capacity(fields.len());
                for reg in fields.iter() {
                    payload.push(self.take(reg, span)?);
                }
                let value = eval.make_variant(constructor, payload, span)?;
                self.put(dest, value, span)?;
                eval.record(Event::VmVariantConstruction);
            }
            Construct::SuspendInert(dest) => {
                if self.image.code.general_actions()
                    || !matches!(
                        eval.p.node(owner).kind,
                        ExprKind::Block {
                            suspended: true,
                            ..
                        }
                    )
                {
                    return Err(invariant(
                        span,
                        "inert suspension left its verified value owner",
                    ));
                }
                let env = eval.capture_environment(owner, self.active.env);
                self.put(
                    dest,
                    V::Action(Rc::new(Action::Block { expr: owner, env })),
                    span,
                )?;
                eval.record(Event::VmInertSuspension);
            }
            Construct::Text(dest) => {
                let node = eval.p.node(owner);
                let ExprKind::Literal(literal) = &node.kind else {
                    return Err(invariant(span, "verified text lacks authored bytes"));
                };
                let value = eval.eval_literal(literal, &node.ty, self.active.env, span)?;
                self.put(dest, value, span)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod watch {
    use std::cell::Cell;

    thread_local! {
        static WATCH: Cell<bool> = const { Cell::new(false) };
        static MACHINE: Cell<bool> = const { Cell::new(false) };
    }

    pub(in crate::hir_eval::engine::scalar_vm) struct Scope(
        &'static std::thread::LocalKey<Cell<bool>>,
        bool,
    );
    impl Drop for Scope {
        fn drop(&mut self) {
            self.0.set(self.1);
        }
    }

    pub(in crate::hir_eval::engine::scalar_vm) fn machine() -> Scope {
        Scope(&MACHINE, MACHINE.replace(true))
    }

    pub(in crate::hir_eval::engine::scalar_vm) fn during<T>(run: impl FnOnce() -> T) -> T {
        let _scope = Scope(&WATCH, WATCH.replace(true));
        run()
    }

    pub(in crate::hir_eval::engine::scalar_vm) fn forbidden() -> bool {
        WATCH.get() && MACHINE.get()
    }
}
