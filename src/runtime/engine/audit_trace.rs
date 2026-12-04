//! Bounded developer attribution of actual recursive evaluator entries.
//! Trace storage is separate from language resources; no authored values or
//! host path strings are copied. IDs and byte offsets refer to the admitted HIR.
use crate::hir::{ExprId, ExprKind, ExprNode, Target};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};

pub(super) const LIMIT_ENV: &str = "FLUX_BACKEND_AUDIT_TRACE_LIMIT";
// Fixed-size records and a fixed line-size bound, independent of source size.
pub(super) const MAX_ENTRIES: usize = 256;

pub(super) fn requested_limit() -> Result<Option<usize>, &'static str> {
    let Some(raw) = std::env::var_os(LIMIT_ENV) else {
        return Ok(None);
    };
    const BAD_LIMIT: &str = "FLUX_BACKEND_AUDIT_TRACE_LIMIT must be an integer from 1 to 256";
    let raw = raw.to_str().ok_or(BAD_LIMIT)?;
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BAD_LIMIT);
    }
    raw.parse()
        .ok()
        .filter(|limit| (1..=MAX_ENTRIES).contains(limit))
        .map(Some)
        .ok_or(BAD_LIMIT)
}

#[derive(Clone, Copy)]
pub(in crate::hir_eval) enum Phase {
    Expression,
    EagerInitialization,
    RootConstruction,
    RootForce,
    OperandPreparation,
    CallbackExecution,
    ResultSettlement,
    Finalization,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Expression => "expression",
            Self::EagerInitialization => "eager_initialization",
            Self::RootConstruction => "root_construction",
            Self::RootForce => "root_force",
            Self::OperandPreparation => "operand_preparation",
            Self::CallbackExecution => "callback_execution",
            Self::ResultSettlement => "result_settlement",
            Self::Finalization => "finalization",
        }
    }
}

#[derive(Clone, Copy)]
struct Context {
    stage: Phase,
    phase: Phase,
    origin: &'static str,
    continuation: &'static str,
}

impl Default for Context {
    fn default() -> Self {
        Self {
            stage: Phase::Expression,
            phase: Phase::Expression,
            origin: "evaluator",
            continuation: "expression",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct MachineLocation {
    pub(super) function: u32,
    pub(super) pc: u32,
    pub(super) expr_id: usize,
    pub(super) instruction: &'static str,
    pub(super) continuation: &'static str,
}

#[derive(Clone, Copy)]
pub(super) struct Delegate {
    pub(super) expr_id: usize,
    pub(super) function: u32,
    pub(super) origin: &'static str,
}

struct Location {
    expr_id: usize,
    syntax_id: usize,
    start: usize,
    end: usize,
    family: &'static str,
    operation: Option<&'static str>,
}

impl Location {
    fn new(id: ExprId, node: &ExprNode) -> Self {
        let (family, target) = match &node.kind {
            ExprKind::Literal(_) => ("literal", None),
            ExprKind::Load(_) => ("load", None),
            ExprKind::Reference(target) => ("reference", Some(target)),
            ExprKind::Call(target, _) => ("call", Some(target)),
            ExprKind::Tuple(_) => ("tuple", None),
            ExprKind::Sequence(_) => ("sequence", None),
            ExprKind::Dictionary(_) => ("dictionary", None),
            ExprKind::Record(_) => ("record", None),
            ExprKind::Cases { .. } => ("cases", None),
            ExprKind::Closure { .. } => ("closure", None),
            ExprKind::Pipeline(_) => ("pipeline", None),
            ExprKind::Fallible { .. } => ("fallible", None),
            ExprKind::Raise { .. } => ("raise", None),
            ExprKind::Propagate { .. } => ("propagate", None),
            ExprKind::Match { .. } => ("match", None),
            ExprKind::Recover { .. } => ("recover", None),
            ExprKind::Block {
                suspended: true, ..
            } => ("suspension", None),
            ExprKind::Block { .. } => ("block", None),
        };
        let operation = match target {
            Some(
                Target::Builtin(op) | Target::Contextual(op, _) | Target::OrderedContext(op, _),
            ) => crate::builtins::for_operation(*op).map(|entry| entry.canonical),
            _ => None,
        };
        Self {
            expr_id: id.0,
            syntax_id: node.source_id.0,
            start: node.span.start,
            end: node.span.end,
            family,
            operation,
        }
    }
}

struct Entry {
    number: usize,
    parent: Option<usize>,
    location: Location,
    context: Context,
    owner: &'static str,
    machine: Option<MachineLocation>,
    refused: bool,
    hir_dispatches: usize,
    first_reference_reason: Option<&'static str>,
    delegate: Option<Delegate>,
}

impl Entry {
    fn json(&self) -> Value {
        let loc = &self.location;
        let context = self.context;
        let machine = self.machine.map(|m| {
            json!({
                "function": m.function,
                "pc": m.pc,
                "expr_id": m.expr_id,
                "instruction": m.instruction,
                "continuation": m.continuation,
            })
        });
        let delegate = self.delegate.map(|d| {
            json!({
                "expr_id": d.expr_id,
                "function": d.function,
                "origin": d.origin,
            })
        });
        json!({
            "number": self.number,
            "parent": self.parent,
            "expr_id": loc.expr_id,
            "syntax_id": loc.syntax_id,
            "start": loc.start,
            "end": loc.end,
            "family": loc.family,
            "operation": loc.operation,
            "stage": context.stage.name(),
            "phase": context.phase.name(),
            "origin": context.origin,
            "continuation": context.continuation,
            "owner": self.owner,
            "machine": machine,
            "refused": self.refused,
            "hir_dispatches": self.hir_dispatches,
            "first_reference_reason": self.first_reference_reason,
            "delegate": delegate,
        })
    }
}

pub(super) struct Trace {
    limit: usize,
    entries: RefCell<Vec<Entry>>,
    allocation_failed: bool,
    active: Cell<Option<usize>>,
    context: Cell<Context>,
    machine: Cell<Option<MachineLocation>>,
}

impl Trace {
    pub(super) fn new(limit: usize) -> Self {
        let mut entries = Vec::new();
        // A failed instrumentation allocation must never replace an authored
        // value or failure. Retain all counts and attest dropped evidence.
        let allocation_failed = entries.try_reserve_exact(limit).is_err();
        Self {
            limit,
            entries: RefCell::new(entries),
            allocation_failed,
            active: Cell::new(None),
            context: Cell::new(Context::default()),
            machine: Cell::new(None),
        }
    }

    pub(super) fn entry<'p>(
        &self,
        number: usize,
        machine: bool,
        refused: bool,
        source: impl FnOnce() -> (ExprId, &'p ExprNode),
    ) -> EntryScope<'_> {
        let parent = self.active.replace(Some(number));
        if !self.allocation_failed && number <= self.limit {
            let (id, src) = source();
            self.entries.borrow_mut().push(Entry {
                number,
                parent,
                location: Location::new(id, src),
                context: self.context.get(),
                owner: if machine { "vm" } else { "hir" },
                machine: self.machine.get(),
                refused,
                hir_dispatches: 0,
                first_reference_reason: None,
                delegate: None,
            });
        }
        EntryScope {
            active: &self.active,
            previous: parent,
        }
    }

    fn update(&self, change: impl FnOnce(&mut Entry)) {
        if let Some(number) = self.active.get() {
            if let Some(entry) = self.entries.borrow_mut().get_mut(number - 1) {
                change(entry);
            }
        }
    }

    pub(super) fn dispatch(&self, why: &'static str) {
        self.update(|entry| {
            entry.hir_dispatches = entry.hir_dispatches.saturating_add(1);
            entry.first_reference_reason.get_or_insert(why);
        });
    }

    pub(super) fn delegate(&self, delegate: Delegate) {
        self.update(|entry| entry.delegate = Some(delegate));
    }

    pub(super) fn phase(
        &self,
        phase: Phase,
        origin: &'static str,
        continuation: &'static str,
        stage: bool,
    ) -> PhaseScope<'_> {
        let previous = self.context.get();
        self.context.set(Context {
            stage: if stage { phase } else { previous.stage },
            phase,
            origin,
            continuation,
        });
        PhaseScope {
            context: &self.context,
            previous,
        }
    }

    pub(super) fn application(&self, shape: bool) -> Option<PhaseScope<'_>> {
        if matches!(self.context.get().phase, Phase::CallbackExecution) {
            return None;
        }
        Some(self.phase(
            Phase::CallbackExecution,
            "application.synchronous",
            if shape {
                "shaped_call"
            } else {
                "ordinary_call"
            },
            false,
        ))
    }

    pub(super) fn machine_location(&self, location: MachineLocation) {
        self.machine.set(Some(location));
    }

    pub(super) fn enter_machine(&self) -> MachineTraceScope<'_> {
        MachineTraceScope {
            machine: &self.machine,
            previous: self.machine.replace(None),
        }
    }

    pub(super) fn extend(&self, record: &mut Value, total: usize) {
        let entries = self.entries.borrow();
        let dropped = total.saturating_sub(entries.len());
        record["reference_trace"] = json!({
            "version": 1,
            "limit": self.limit,
            "recorded": entries.len(),
            "dropped": dropped,
            "complete": dropped == 0 && !self.allocation_failed,
            "allocation_failed": self.allocation_failed,
            "entries": entries.iter().map(Entry::json).collect::<Vec<_>>(),
        });
    }
}

pub(super) struct EntryScope<'a> {
    active: &'a Cell<Option<usize>>,
    previous: Option<usize>,
}
impl Drop for EntryScope<'_> {
    fn drop(&mut self) {
        self.active.set(self.previous);
    }
}

pub(in crate::hir_eval) struct PhaseScope<'a> {
    context: &'a Cell<Context>,
    previous: Context,
}
impl Drop for PhaseScope<'_> {
    fn drop(&mut self) {
        self.context.set(self.previous);
    }
}

pub(super) struct MachineTraceScope<'a> {
    machine: &'a Cell<Option<MachineLocation>>,
    previous: Option<MachineLocation>,
}
impl Drop for MachineTraceScope<'_> {
    fn drop(&mut self) {
        self.machine.set(self.previous);
    }
}
