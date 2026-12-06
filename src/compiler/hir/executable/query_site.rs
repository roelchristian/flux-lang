//! Exact HIR-origin proof for one query barrier and its strict terminal.
//! Owned terminals accept an inline producer, a checked same-frame alias,
//! an exact callback-free Distinct chain, or a narrowly verified donor return.
//! Neither a result type nor storage proves an executable plan.
use super::super::kernel_call::{
    native_closed_record_row, native_whole_type, KernelCallDescriptor,
};
use super::empty_query::EmptyQueryPlan;
use super::*;
use crate::hir::{DirectSlot, EvidencePlan, TableSchema};

pub(crate) const QUERY_DEMAND_PLAN_LIMIT: usize = 24;
const QUERY_LOCAL_ALIAS_LIMIT: u8 = 32;

/// This type fits a register; it does not itself authorize invocation.
pub(super) fn reshape_signature(ty: &Type) -> bool {
    matches!(ty, Type::Fun(input, output)
        if matches!(input.as_ref(), Type::Table(_))
            && matches!(output.as_ref(), Type::Table(_))
            && native_whole_type(input)
            && native_whole_type(output))
}

/// The first Window cohort takes a closed record table and returns one
/// sequence of primitive scores. Representation admission is not plan proof.
pub(crate) fn window_signature(ty: &Type) -> bool {
    matches!(ty, Type::Fun(input, output)
        if matches!(input.as_ref(), Type::Table(_))
            && matches!(output.as_ref(), Type::Seq(_))
            && native_whole_type(input)
            && native_whole_type(output))
}

pub(super) fn window_register(ty: &Type) -> bool {
    window_signature(ty) || positional_window_row(ty).is_some()
}

fn positional_window_row(ty: &Type) -> Option<&[Type]> {
    let Type::Tuple(fields) = (match ty {
        Type::Table(row) => row.as_ref(),
        _ => ty.query_row()?,
    }) else {
        return None;
    };
    matches!(fields.as_slice(), [before, Type::Prim(_)] if native_closed_record_row(before))
        .then_some(fields)
}

fn positional_layout<'a>(call: &KernelCallDescriptor<'a>) -> Option<&'a [Type]> {
    let fields = positional_window_row(call.result())?;
    matches!(call.schema()?.as_ref(), crate::hir::TableSchema::Positional(schema)
        if schema.as_slice() == fields)
    .then_some(fields)
}

fn limit_input(source: &HirProgram, call: &KernelCallDescriptor<'_>) -> Option<ExprId> {
    let [count, child] = call.operands() else {
        return None;
    };
    (source.arena.get(count.0)?.ty == Type::Prim(Prim::N)
        && &source.arena.get(child.0)?.ty == call.result())
    .then_some(*child)
}

#[derive(Clone, Copy, PartialEq)]
enum Plan {
    LocalReshape,
    LocalDistinct,
    InlineBeforeWindow,
    InlineWindow,
}

#[derive(Clone, Copy, PartialEq)]
enum ReturnedPlan {
    Window,
    LimitedReshape,
}

impl ReturnedPlan {
    fn arity(self) -> usize {
        match self {
            Self::Window => 1,
            Self::LimitedReshape => 2,
        }
    }

    fn barrier(self) -> CoreOp {
        match self {
            Self::Window => CoreOp::QueryWindow,
            Self::LimitedReshape => CoreOp::QueryReshape,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct QuerySite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    /// The live constructor callback, or the single required callback on
    /// a returned-query terminal. Other terminals derive bounded native
    /// demand from the plan without adding such a single-callback constraint.
    pub(crate) callback: Option<FunctionId>,
    pub(crate) distinct_terminal: bool,
    /// Complete authored-callable coverage is separate from the live native
    /// plan proof required before opening a generic materialization cursor.
    pub(crate) generic: bool,
    pub(crate) empty_plan: Option<EmptyQueryPlan>,
}

impl QuerySite {
    pub(super) fn admit_generic(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        let [input] = call.operands() else {
            return None;
        };
        (Self::terminal_signature(call.operation(), &source.node(*input).ty, call.result())
            && call.lift().is_none()
            && source.node(origin).callee_type.is_none())
        .then_some(Self {
            origin,
            operation: call.operation(),
            callback: None,
            distinct_terminal: false,
            generic: true,
            empty_plan: None,
        })
    }

    pub(super) fn admit_empty_plan(
        source: &HirProgram,
        origin: ExprId,
        plan: EmptyQueryPlan,
    ) -> Option<Self> {
        let mut site = Self::admit_generic(source, origin)?;
        if site.operation != CoreOp::QueryMaterialize {
            return None;
        }
        site.empty_plan = Some(plan);
        Some(site)
    }

    pub(super) fn terminal_signature(operation: CoreOp, input: &Type, output: &Type) -> bool {
        let Some(input_row) = input.query_row() else {
            return false;
        };
        match (operation, output) {
            (CoreOp::QueryMaterialize, Type::Table(row)) => equivalent_type(input_row, row),
            (CoreOp::QueryProfile, Type::Record(record)) => {
                record.tail.is_none()
                    && record.fields.len() == 4
                    && record.fields.iter().all(|(name, ty)| match name.as_str() {
                        "plan" => *ty == Type::Prim(Prim::S),
                        "rows" | "work" => *ty == Type::Prim(Prim::N),
                        "table" => {
                            matches!(ty, Type::Table(row) if equivalent_type(row, input_row))
                        }
                        _ => false,
                    })
                    && ["plan", "rows", "work", "table"]
                        .iter()
                        .all(|name| record.fields.iter().any(|(field, _)| field == name))
            }
            _ => false,
        }
    }

    pub(super) fn can_stage(op: CoreOp, window_lane: bool) -> bool {
        matches!(op, CoreOp::QueryReshape | CoreOp::QueryMaterialize)
            || window_lane
                && matches!(
                    op,
                    CoreOp::QueryWindow | CoreOp::QueryLimit | CoreOp::QueryDistinct
                )
    }

    fn barrier_callback(
        source: &HirProgram,
        call: &KernelCallDescriptor<'_>,
        bindings: &captura::CapturaBindings,
        owner: &impl Fn(ExprId) -> Option<FunctionId>,
    ) -> Option<(FunctionId, ExprId)> {
        let [callback, child] = call.operands() else {
            return None;
        };
        let ty = &source.arena.get(callback.0)?.ty;
        let Type::Fun(input, output) = ty else {
            return None;
        };
        let Type::Table(before) = input.as_ref() else {
            return None;
        };
        if source.arena.get(child.0)?.ty.query_row()? != before.as_ref() {
            return None;
        }
        match (call.operation(), output.as_ref()) {
            (CoreOp::QueryReshape, Type::Table(after))
                if reshape_signature(ty) && call.result().query_row()? == after.as_ref() => {}
            (CoreOp::QueryWindow, Type::Seq(score)) if window_signature(ty) => {
                let [row, cell] = positional_layout(call)? else {
                    return None;
                };
                if row != before.as_ref() || cell != score.as_ref() {
                    return None;
                }
            }
            _ => return None,
        }
        let flow = bindings.flow(source, *callback)?;
        let descriptor = source.callable_descriptor(flow.body)?;
        if flow.arity != 1
            || flow.bound != 0
            || &descriptor.declared != ty
            || descriptor.shape_contract.is_some()
        {
            return None;
        }
        Some((owner(flow.body)?, *child))
    }

    fn owned_plan(
        source: &HirProgram,
        mut id: ExprId,
        bindings: &captura::CapturaBindings,
        owner: &impl Fn(ExprId) -> Option<FunctionId>,
        plan: Plan,
    ) -> Option<()> {
        let ir = ExecutionIr::from_prepared(source);
        let slots = source.lexical_slots()?;
        let mut stages = QUERY_DEMAND_PLAN_LIMIT;
        let mut aliases = QUERY_LOCAL_ALIAS_LIMIT;
        let mut need_window = plan == Plan::InlineWindow;
        let mut need_distinct = plan == Plan::LocalDistinct;
        loop {
            let node = source.arena.get(id.0)?;
            if let ExprKind::Load(symbol) = &node.kind {
                if !matches!(plan, Plan::LocalReshape | Plan::LocalDistinct) {
                    return None;
                }
                aliases = aliases.checked_sub(1)?;
                let bound = slots.binding(*symbol)?;
                if bound.layout == LayoutId::ROOT
                    || slots.read(id) != Some(crate::hir::DirectSlot::Current(bound.index))
                {
                    return None;
                }
                // The successful read still uses the authored bytecode and
                // initialization checks. Do not descend through arbitrary
                // producers or use another activation's value as its proof.
                let value = bindings.immutable_value(*symbol)?;
                if source.arena.get(value.0)?.ty != node.ty || node.ty.query_row().is_none() {
                    return None;
                }
                id = value;
                continue;
            }
            stages = stages.checked_sub(1)?;
            let call = ir.kernel_call(id)?;
            if call.lift().is_some()
                || if need_window {
                    positional_layout(&call).is_none()
                } else {
                    !native_whole_type(call.result())
                }
            {
                return None;
            }
            let row = call.result().query_row()?;
            if plan == Plan::LocalDistinct {
                let Type::Record(record) = row else {
                    return None;
                };
                if !matches!(call.schema()?.as_ref(), TableSchema::Named(fields) if fields == &record.fields)
                {
                    return None;
                }
            }
            match (call.operation(), call.operands()) {
                (CoreOp::QueryFrom, [input]) if !need_window && !need_distinct => {
                    let Type::Table(input_row) = &source.arena.get(input.0)?.ty else {
                        return None;
                    };
                    return (input_row.as_ref() == row).then_some(());
                }
                (CoreOp::QueryLimit, _) => id = limit_input(source, &call)?,
                (CoreOp::QueryDistinct, [child]) if plan == Plan::LocalDistinct => {
                    if &source.node(*child).ty != call.result() {
                        return None;
                    }
                    id = *child;
                    need_distinct = false;
                }
                (CoreOp::QueryReshape, _) if !need_window && plan != Plan::LocalDistinct => {
                    let (_, child) = Self::barrier_callback(source, &call, bindings, owner)?;
                    id = child;
                }
                (CoreOp::QueryWindow, _) if need_window => {
                    let (_, child) = Self::barrier_callback(source, &call, bindings, owner)?;
                    need_window = false;
                    id = child;
                }
                _ => return None,
            }
        }
    }

    /// Close one return-to-demand edge without treating a query result
    /// signature as a plan. The normal VM call/return and immutable loads
    /// still execute; this independently identifies the successful donor
    /// and the exact callback that the terminal must find on its result.
    fn returned_plan(
        source: &HirProgram,
        mut producer: ExprId,
        plan: ReturnedPlan,
        bindings: &captura::CapturaBindings,
        owner: &impl Fn(ExprId) -> Option<FunctionId>,
    ) -> Option<FunctionId> {
        let slots = source.lexical_slots()?;
        let mut aliases = QUERY_LOCAL_ALIAS_LIMIT;
        while let ExprKind::Load(symbol) = &source.arena.get(producer.0)?.kind {
            aliases = aliases.checked_sub(1)?;
            let slot = slots.binding(*symbol)?;
            if slot.layout == LayoutId::ROOT
                || slots.read(producer) != Some(DirectSlot::Current(slot.index))
            {
                return None;
            }
            let value = bindings.immutable_value(*symbol)?;
            if source.node(value).ty != source.node(producer).ty {
                return None;
            }
            producer = value;
        }
        let call = source.node(producer);
        let ExprKind::Call(Target::Symbol(symbol), args) = &call.kind else {
            return None;
        };
        if args.len() != plan.arity() {
            return None;
        }
        let slot = slots.binding(*symbol)?;
        if slot.layout != LayoutId::ROOT
            || slots.read(producer) != Some(DirectSlot::Root(slot.index))
            || call.lift_mode.is_some()
        {
            return None;
        }
        let body = bindings.callable_body(*symbol)?;
        // The ordinary direct-call verifier checks the donor's executable
        // body, operands and result at the exact authored producer call.
        // `owner` is for the deferred (necessarily unary) callback only.
        let donor = source.callable_descriptor(body)?;
        if donor.body != body
            || donor.formals.len() != plan.arity()
            || donor.open_rows
            || donor.shape_contract.is_some()
            || !matches!(donor.evidence, EvidencePlan::Closed)
            || call
                .callee_type
                .as_ref()
                .is_some_and(|ty| ty != &donor.declared)
            || source.node(body).ty != call.ty
        {
            return None;
        }
        let layout = slots.entry(body)?;
        let mut result = &donor.declared;
        for (index, (actual, formal)) in args.iter().zip(donor.formals.iter()).enumerate() {
            let Type::Fun(input, rest) = result else {
                return None;
            };
            let slot = slots.binding(*formal)?;
            if slot.layout != layout
                || slot.index != index
                || input.as_ref() != &source.node(*actual).ty
                || if index + 1 == plan.arity() {
                    !matches!(input.as_ref(), Type::Table(row) if native_closed_record_row(row))
                } else {
                    input.as_ref() != &Type::Prim(Prim::Z)
                }
            {
                return None;
            }
            result = rest;
        }
        if result != &call.ty {
            return None;
        }
        let formal = *donor.formals.last()?;
        let actual_table = &source.node(*args.last()?).ty;
        // A sole lexical callback and one explicitly allowed plan shape.
        // This is not a general proof of block, branch or formal returns.
        let ExprKind::Block {
            suspended: false,
            steps,
            tail: Some(tail),
        } = &source.node(body).kind
        else {
            return None;
        };
        let [Step::Define(callback)] = steps.as_slice() else {
            return None;
        };
        let callback_slot = slots.binding(callback.symbol)?;
        if slots.block(body) != Some(callback_slot.layout) {
            return None;
        }
        let ir = ExecutionIr::from_prepared(source);
        let barrier = match plan {
            ReturnedPlan::Window => *tail,
            ReturnedPlan::LimitedReshape => {
                let limit = ir.kernel_call(*tail)?;
                if limit.operation() != CoreOp::QueryLimit
                    || limit.lift().is_some()
                    || limit.result() != &call.ty
                {
                    return None;
                }
                limit_input(source, &limit)?
            }
        };
        let barrier = ir.kernel_call(barrier)?;
        let [reference, child] = barrier.operands() else {
            return None;
        };
        if barrier.operation() != plan.barrier()
            || barrier.lift().is_some()
            || barrier.result() != &call.ty
            || !matches!(source.node(*reference).kind,
                ExprKind::Reference(Target::Symbol(symbol)) if symbol == callback.symbol)
            || slots.read(*reference) != Some(DirectSlot::Current(callback_slot.index))
            || bindings.flow(source, *reference)?.body != callback.body
        {
            return None;
        }
        let source_call = ir.kernel_call(*child)?;
        let [source_table] = source_call.operands() else {
            return None;
        };
        if source_call.operation() != CoreOp::QueryFrom
            || source_call.lift().is_some()
            || !matches!(source.node(*source_table).kind, ExprKind::Load(symbol) if symbol == formal)
            || &source.node(*source_table).ty != actual_table
        {
            return None;
        }
        Self::barrier_callback(source, &barrier, bindings, owner).map(|(callback, _)| callback)
    }

    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        bindings: &captura::CapturaBindings,
        window_lane: bool,
        owner: impl Fn(ExprId) -> Option<FunctionId>,
    ) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        if call.lift().is_some() || !Self::can_stage(call.operation(), window_lane) {
            return None;
        }
        let mut distinct_terminal = false;
        let callback = match (call.operation(), call.operands()) {
            (CoreOp::QueryMaterialize, [input]) => {
                let Type::Table(row) = call.result() else {
                    return None;
                };
                if source.arena.get(input.0)?.ty.query_row()? != row.as_ref() {
                    return None;
                }
                let (inline, returned) = if native_whole_type(call.result()) {
                    (Plan::LocalReshape, ReturnedPlan::LimitedReshape)
                } else if window_lane && positional_layout(&call).is_some() {
                    (Plan::InlineWindow, ReturnedPlan::Window)
                } else {
                    return None;
                };
                if Self::owned_plan(source, *input, bindings, &owner, inline).is_some() {
                    None
                } else if window_lane
                    && inline == Plan::LocalReshape
                    && Self::owned_plan(source, *input, bindings, &owner, Plan::LocalDistinct)
                        .is_some()
                {
                    distinct_terminal = true;
                    None
                } else if window_lane {
                    // The same startup-verified composed lane gates both
                    // returned cohorts. Preview never assumes these edges.
                    Some(Self::returned_plan(
                        source, *input, returned, bindings, &owner,
                    )?)
                } else {
                    return None;
                }
            }
            (CoreOp::QueryReshape, _) if native_whole_type(call.result()) => {
                Some(Self::barrier_callback(source, &call, bindings, &owner)?.0)
            }
            (CoreOp::QueryWindow, _) => {
                let (callback, child) = Self::barrier_callback(source, &call, bindings, &owner)?;
                Self::owned_plan(source, child, bindings, &owner, Plan::InlineBeforeWindow)?;
                Some(callback)
            }
            (CoreOp::QueryDistinct, _) => {
                Self::owned_plan(source, origin, bindings, &owner, Plan::LocalDistinct)?;
                None
            }
            (CoreOp::QueryLimit, _) if positional_layout(&call).is_some() => {
                Self::owned_plan(source, origin, bindings, &owner, Plan::InlineWindow)?;
                None
            }
            _ => return None,
        };
        Some(Self {
            origin,
            operation: call.operation(),
            callback,
            distinct_terminal,
            generic: false,
            empty_plan: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNED: &str = include_str!("../../../../tests/fixtures/traversal/query-owned.flx");

    #[test]
    fn generic_query_materialization_requires_complete_callables_and_exact_return_custody() {
        let syntax = crate::parser::parse("<< query\nrows := #: .{key := [1z 0z], slot := [1z 2z]}\nplan := query.sort .key 0b (query.from rows)\nfirst := query.profile plan\nsecond := query.run plan\n! =>\n    0n\n").unwrap();
        let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = ready.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        verify::module(ir, &image).unwrap();
        let terminals: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(slot, call)| match call.callee {
                Callee::Query(site) if site.generic => Some((slot, site)),
                _ => None,
            })
            .collect();
        let &[(slot, original), (_, foreign)] = terminals.as_slice() else {
            panic!("two independent generic query terminals");
        };
        assert_eq!(original.operation, CoreOp::QueryProfile);
        assert_eq!(foreign.operation, CoreOp::QueryMaterialize);
        image.complete_callables = false;
        assert!(verify::module(ir, &image).is_err());
        image.complete_callables = true;
        for forged in [
            foreign,
            QuerySite {
                generic: false,
                ..original
            },
            QuerySite {
                operation: CoreOp::QuerySort,
                ..original
            },
        ] {
            image.sites[slot].callee = Callee::Query(forged);
            assert!(verify::module(ir, &image).is_err());
        }
        image.sites[slot].callee = Callee::Native(crate::hir::NativeKernelSite {
            origin: original.origin,
            operation: original.operation,
            family: crate::hir::KernelFamily::Query,
        });
        assert!(
            verify::module(ir, &image).is_err(),
            "a generic terminal cannot inherit a recursive native bridge"
        );
        image.sites[slot].callee = Callee::Query(original);
        let window = image.sites[slot].operands;
        image.sites[slot].operands.first.0 += 1;
        assert!(verify::module(ir, &image).is_err());
        image.sites[slot].operands = window;
        let at = image
            .code
            .iter()
            .position(
                |loc| matches!(loc.op, Instruction::Call { site, .. } if site.0 as usize == slot),
            )
            .unwrap();
        let finish = image.code[at + 1].clone();
        image.code[at + 1].op = Instruction::Finish(Reg(u16::MAX));
        assert!(verify::module(ir, &image).is_err());
        image.code[at + 1] = finish;
        verify::module(ir, &image).unwrap();
    }

    #[test]
    fn query_terminal_is_bound_to_the_inline_plan_and_exact_callback() {
        let syntax = crate::parser::parse(OWNED).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::islands(ir).unwrap();
        verify::module(ir, &image).unwrap();
        let find = |image: &ExecutableModule, op| {
            image
                .sites
                .iter()
                .enumerate()
                .find_map(|(i, call)| match call.callee {
                    Callee::Query(site) if site.operation == op => Some((i, site)),
                    _ => None,
                })
                .expect("exact query operation site")
        };
        let (i, terminal) = find(&image, CoreOp::QueryMaterialize);
        let (j, reshape) = find(&image, CoreOp::QueryReshape);
        image.sites[j].callee = Callee::Query(QuerySite {
            callback: None,
            ..reshape
        });
        assert!(verify::module(ir, &image).is_err());
        image.sites[j].callee = Callee::Query(reshape);
        image.sites[i].callee = Callee::Query(QuerySite {
            origin: reshape.origin,
            ..terminal
        });
        assert!(verify::module(ir, &image).is_err());
        image.sites[i].callee = Callee::Native(
            super::super::super::NativeKernelSite::admit(ir, terminal.origin).unwrap(),
        );
        assert!(verify::module(ir, &image).is_err());

        // An isolated callback-free terminal must reject downgrade even
        // without a second strict site to trigger the owner-graph check.
        let only_source = OWNED.replace(
            "query.limit 1n (query.reshape &checked (query.from input))",
            "query.from input",
        );
        let syntax = crate::parser::parse(&only_source).unwrap();
        let simple = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let simple = simple.execution_ir();
        let mut image = lower::islands(simple).unwrap();
        verify::module(simple, &image).unwrap();
        let (i, terminal) = find(&image, CoreOp::QueryMaterialize);
        image.sites[i].callee = Callee::Native(
            super::super::super::NativeKernelSite::admit(simple, terminal.origin).unwrap(),
        );
        assert!(verify::module(simple, &image).is_err());
    }

    const TERMINAL: &str = "query.run (query.limit 1n (query.reshape &checked (query.from input)))";
    const STORED: &str =
        include_str!("../../../../tests/fixtures/relations/query-aliases/stored-repeat.flx");
    const OPAQUE: &str =
        include_str!("../../../../tests/fixtures/relations/query-aliases/opaque-formal.flx");
    const RETURNED: &str =
        include_str!("../../../../tests/fixtures/relations/query-aliases/opaque-returned.flx");
    const RELAY: &str =
        include_str!("../../../../tests/fixtures/relations/query-aliases/opaque-relay.flx");

    #[test]
    fn stored_local_terminal_cannot_be_relabelled_or_downgraded() {
        let syntax = crate::parser::parse(STORED).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::islands(ir).unwrap();
        verify::module(ir, &image).unwrap();
        let terminals: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(i, call)| match call.callee {
                Callee::Query(site) if site.operation == CoreOp::QueryMaterialize => {
                    Some((i, site))
                }
                _ => None,
            })
            .collect();
        let [(first, a), (second, b)] = terminals.as_slice() else {
            panic!("expected two independently verified materializations");
        };
        image.sites[*first].callee = Callee::Query(*b);
        assert!(verify::module(ir, &image).is_err());
        image.sites[*first].callee = Callee::Query(*a);
        image.sites[*second].callee =
            Callee::Native(super::super::super::NativeKernelSite::admit(ir, b.origin).unwrap());
        assert!(verify::module(ir, &image).is_err());
    }

    fn terminal_owner(source: &str) -> bool {
        terminal_owner_in(source, false)
    }

    fn terminal_owner_in(source: &str, composed: bool) -> bool {
        let syntax = crate::parser::parse(source).unwrap();
        let plan = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = plan.execution_ir();
        let source = ir.program();
        let terminal = (0..source.arena.len())
            .map(ExprId)
            .find(|&id| {
                ir.kernel_call(id)
                    .is_some_and(|call| call.operation() == CoreOp::QueryMaterialize)
            })
            .unwrap();
        QuerySite::admit(
            source,
            terminal,
            &captura::CapturaBindings::new(source, true),
            composed,
            |body| (source.callable_descriptor(body)?.formals.len() == 1).then_some(FunctionId(0)),
        )
        .is_some()
    }

    #[test]
    fn opaque_formals_and_nonlocal_queries_are_not_owned_terminal_producers() {
        assert!(!terminal_owner(OPAQUE));
        assert!(!terminal_owner(RETURNED));
        assert!(terminal_owner_in(RETURNED, true));
        assert!(!terminal_owner_in(OPAQUE, true));
        assert!(!terminal_owner_in(RELAY, true));
        let captured = OWNED.replace(
            TERMINAL,
            "staged := query.limit 1n (query.reshape &checked (query.from input))\n    read(x:z):#.{id:z} := query.run staged\n    read 0z",
        );
        assert!(!terminal_owner(&captured));
    }

    #[test]
    fn alias_budget_is_independent_of_the_query_stage_budget() {
        let template = |count| {
            let mut bindings =
                String::from("q0 := query.limit 1n (query.reshape &checked (query.from input))");
            for i in 1..count {
                use std::fmt::Write;
                write!(bindings, "\n    q{i} := q{}", i - 1).unwrap();
            }
            use std::fmt::Write;
            write!(bindings, "\n    query.run q{}", count - 1).unwrap();
            OWNED.replace(TERMINAL, &bindings)
        };
        assert!(terminal_owner(&template(QUERY_LOCAL_ALIAS_LIMIT)));
        assert!(!terminal_owner(&template(QUERY_LOCAL_ALIAS_LIMIT + 1)));
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;

    const DIRECT: &str =
        include_str!("../../../../tests/fixtures/relations/query-window/direct.flx");
    const LENGTH_FAULT: &str =
        include_str!("../../../../tests/fixtures/relations/query-window/length-fault.flx");
    const RETURNED: &str =
        include_str!("../../../../tests/fixtures/relations/query-window/opaque-returned.flx");

    #[test]
    fn distinct_terminal_requires_its_exact_composed_plan_proof() {
        let source =
            include_str!("../../../../tests/fixtures/relations/query-aliases/owned-distinct.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let island = ExecutableModule::admit_islands(ir).unwrap().unwrap();
        let selected = ownership::select_startup(ir, [None, Some(&island)]).unwrap();
        let startup = selected.plan().unwrap();
        let mut image = ExecutableModule::admit_composed_actions(ir, startup)
            .unwrap()
            .expect("strict Distinct must have a composed image");
        let (index, terminal) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, site)| match site.callee {
                Callee::Query(query) if query.operation == CoreOp::QueryMaterialize => {
                    Some((index, query))
                }
                _ => None,
            })
            .unwrap();
        assert!(terminal.distinct_terminal);
        assert_eq!(terminal.callback, None);
        let verify =
            |image: &ExecutableModule| verify::module_with_startup(ir, image, Some(startup));
        verify(&image).unwrap();
        image.sites[index].callee = Callee::Query(QuerySite {
            distinct_terminal: false,
            ..terminal
        });
        assert!(
            verify(&image).is_err(),
            "not interchangeable with a barrier terminal"
        );
        image.sites[index].callee = Callee::Query(terminal);
        assert!(verify::module(ir, &image).is_err(), "strict startup only");
        verify(&image).unwrap();
    }

    #[test]
    fn returned_window_requires_the_authoritative_return_and_callback() {
        let source = RETURNED.replace(
            "build(input",
            "foreign(t:#.{ id: z }): [z] := [300z 100z 200z]\nbuild(input",
        );
        assert_returned_callback(&source, 1);
    }

    #[test]
    fn returned_reshape_requires_the_authoritative_return_and_callback() {
        let source =
            include_str!("../../../../tests/fixtures/relations/query-aliases/opaque-returned.flx")
                .replace(
                    "build(gate",
                    "foreign(t:#.{id:z}):#.{id:z} := t\nbuild(gate",
                );
        assert_returned_callback(&source, 2);
    }

    fn assert_returned_callback(source: &str, donor_arity: u16) {
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let island = ExecutableModule::admit_islands(ir).unwrap().unwrap();
        let selected = ownership::select_startup(ir, [None, Some(&island)]).unwrap();
        let startup = selected.plan().unwrap();
        let mut image = ExecutableModule::admit_composed_actions(ir, startup)
            .unwrap()
            .expect("only an exact named donor must extend a returned-query terminal");
        assert!(image.sites.iter().any(|site| {
            let Callee::Direct(target) = site.callee else {
                return false;
            };
            let donor = &image.functions[target.0 as usize];
            let Ty::Whole(result) = donor.result else {
                return false;
            };
            matches!(donor.origin, Origin::Named { .. })
                && donor.arity == donor_arity
                && image.whole_types[usize::from(result)].query_row().is_some()
        }), "the production image must lower the actual donor as an ordinary direct query-returning call");
        let (index, terminal) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(i, site)| match site.callee {
                Callee::Query(query) if query.operation == CoreOp::QueryMaterialize => {
                    Some((i, query))
                }
                _ => None,
            })
            .unwrap();
        let callback = terminal
            .callback
            .expect("returned terminal's exact callback");
        let correct = &image.functions[callback.0 as usize];
        assert!(matches!(correct.origin, Origin::Scoped { .. }));
        let foreign = image
            .functions
            .iter()
            .enumerate()
            .find_map(|(i, fun)| {
                (matches!(fun.origin, Origin::Named { .. })
                    && fun.arity == correct.arity
                    && fun.result == correct.result
                    && fun.registers.first() == correct.registers.first()
                    && fun.origin != correct.origin)
                    .then_some(FunctionId(i as u32))
            })
            .expect("same-signature wrong-origin callback");
        let verify =
            |image: &ExecutableModule| verify::module_with_startup(ir, image, Some(startup));
        verify(&image).unwrap();
        for forged in [None, Some(foreign)] {
            image.sites[index].callee = Callee::Query(QuerySite {
                callback: forged,
                ..terminal
            });
            assert!(verify(&image).is_err());
        }
        image.sites[index].callee = Callee::Query(terminal);
        assert!(
            verify::module(ir, &image).is_err(),
            "startup proof is mandatory"
        );
        verify(&image).unwrap();
    }

    #[test]
    fn window_and_positional_limit_require_the_strict_lane_and_exact_inline_origin() {
        let source = crate::parser::parse(LENGTH_FAULT).unwrap();
        let prepared = crate::semantic::prepare(&source, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let bindings = captura::CapturaBindings::new(ir.program(), true);
        for op in [
            CoreOp::QueryWindow,
            CoreOp::QueryLimit,
            CoreOp::QueryMaterialize,
        ] {
            let id = (0..ir.program().arena.len())
                .map(ExprId)
                .find(|&id| {
                    ir.kernel_call(id)
                        .is_some_and(|call| call.operation() == op)
                })
                .unwrap();
            let claim = |ir: ExecutionIr<'_>, window_lane| {
                QuerySite::admit(ir.program(), id, &bindings, window_lane, |_| {
                    Some(FunctionId(7))
                })
            };
            assert!(claim(ir, false).is_none(), "{op:?}");
            let site = claim(ir, true).unwrap();
            assert_eq!(site.operation, op);
            assert_eq!(
                site.callback,
                (op == CoreOp::QueryWindow).then_some(FunctionId(7))
            );
            let mut forged = ir.program().clone();
            let node = &mut forged.arena[id.0];
            node.table_schema = Some(std::rc::Rc::new(crate::hir::TableSchema::Positional(vec![
                Type::Prim(Prim::Z),
                Type::Prim(Prim::N),
            ])));
            assert!(claim(ExecutionIr::from_prepared(&forged), true).is_none());
        }
    }

    #[test]
    fn composed_window_verifier_rejects_wrong_callable_operand_and_terminal_origin() {
        let source = DIRECT.replace(
            "    query.run",
            "    sibling(t:#.{ id: z }): [z] := [300z 100z 200z]\n    query.run",
        );
        let syntax = crate::parser::parse(&source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let island = ExecutableModule::admit_islands(ir).unwrap().unwrap();
        let selected = ownership::select_startup(ir, [None, Some(&island)]).unwrap();
        let startup = selected.plan().unwrap();
        let mut image = ExecutableModule::admit_composed_actions(ir, startup)
            .unwrap()
            .expect("direct Window must lower in the strict composed image");

        let site = |image: &ExecutableModule, op| {
            image
                .sites
                .iter()
                .enumerate()
                .find_map(|(idx, call)| match call.callee {
                    Callee::Query(site) if site.operation == op => Some((idx, site)),
                    _ => None,
                })
                .expect("verified Window site")
        };
        let (w, window) = site(&image, CoreOp::QueryWindow);
        let (t, terminal) = site(&image, CoreOp::QueryMaterialize);
        let callback = window.callback.unwrap();
        let sibling = image
            .functions
            .iter()
            .enumerate()
            .find_map(|(i, fun)| {
                let id = FunctionId(i as u32);
                let correct = &image.functions[callback.0 as usize];
                (id != callback
                    && matches!(fun.origin, Origin::Scoped { .. })
                    && fun.arity == correct.arity
                    && fun.result == correct.result
                    && fun.registers.first() == correct.registers.first()
                    && fun.origin != correct.origin)
                    .then_some(id)
            })
            .unwrap();
        let verify =
            |image: &ExecutableModule| verify::module_with_startup(ir, image, Some(startup));
        verify(&image).unwrap();
        image.sites[w].callee = Callee::Query(QuerySite {
            callback: Some(sibling),
            ..window
        });
        assert!(verify(&image).is_err());
        image.sites[w].callee = Callee::Query(window);
        let operands = image.sites[w].operands;
        image.sites[w].operands.first.0 += 1;
        assert!(verify(&image).is_err());
        image.sites[w].operands = operands;
        image.sites[t].callee = Callee::Query(QuerySite {
            origin: window.origin,
            ..terminal
        });
        assert!(verify(&image).is_err());
        image.sites[t].callee = Callee::Query(terminal);
        assert!(
            verify::module(ir, &image).is_err(),
            "startup proof is mandatory"
        );
        verify(&image).unwrap();
    }
}
