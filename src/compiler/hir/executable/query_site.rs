//! Exact HIR-origin proof for one query barrier and its strict terminal.
//! Owned terminals accept only an inline producer or an independently
//! resolved same-frame immutable alias of that producer. Storage itself
//! is not evidence of an executable plan.
use super::super::kernel_call::native_whole_type;
use super::*;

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct QuerySite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) callback: Option<FunctionId>,
}

impl QuerySite {
    pub(super) fn can_stage(op: CoreOp) -> bool {
        matches!(op, CoreOp::QueryReshape | CoreOp::QueryMaterialize)
    }

    fn reshape_callback(
        source: &HirProgram,
        args: &[ExprId],
        result: &Type,
        bindings: &captura::CapturaBindings,
        owner: &impl Fn(ExprId) -> Option<FunctionId>,
    ) -> Option<FunctionId> {
        let [callback, child] = args else { return None };
        let ty = &source.arena.get(callback.0)?.ty;
        let Type::Fun(input, output) = ty else {
            return None;
        };
        let Type::Table(before) = input.as_ref() else {
            return None;
        };
        let Type::Table(after) = output.as_ref() else {
            return None;
        };
        let child = &source.arena.get(child.0)?.ty;
        if child.query_row()? != before.as_ref()
            || result.query_row()? != after.as_ref()
            || !reshape_signature(ty)
        {
            return None;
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
        owner(flow.body)
    }

    fn owned_plan(
        source: &HirProgram,
        mut id: ExprId,
        bindings: &captura::CapturaBindings,
        owner: &impl Fn(ExprId) -> Option<FunctionId>,
    ) -> Option<()> {
        let ir = ExecutionIr::from_prepared(source);
        let slots = source.lexical_slots()?;
        let mut stages = QUERY_DEMAND_PLAN_LIMIT;
        let mut aliases = QUERY_LOCAL_ALIAS_LIMIT;
        loop {
            let node = source.arena.get(id.0)?;
            if let ExprKind::Load(symbol) = &node.kind {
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
            if call.lift().is_some() || !native_whole_type(call.result()) {
                return None;
            }
            let row = call.result().query_row()?;
            match (call.operation(), call.operands()) {
                (CoreOp::QueryFrom, [input]) => {
                    let Type::Table(input_row) = &source.arena.get(input.0)?.ty else {
                        return None;
                    };
                    return (input_row.as_ref() == row).then_some(());
                }
                (CoreOp::QueryLimit, [count, child])
                    if source.arena.get(count.0)?.ty == Type::Prim(Prim::N)
                        && &source.arena.get(child.0)?.ty == call.result() =>
                {
                    id = *child;
                }
                (CoreOp::QueryReshape, args @ [_, child]) => {
                    Self::reshape_callback(source, args, call.result(), bindings, owner)?;
                    id = *child;
                }
                _ => return None,
            }
        }
    }

    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        bindings: &captura::CapturaBindings,
        owner: impl Fn(ExprId) -> Option<FunctionId>,
    ) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        if call.lift().is_some() || !native_whole_type(call.result()) {
            return None;
        }
        let callback = match (call.operation(), call.operands()) {
            (CoreOp::QueryMaterialize, [input]) => {
                let Type::Table(row) = call.result() else {
                    return None;
                };
                if source.arena.get(input.0)?.ty.query_row()? != row.as_ref() {
                    return None;
                }
                Self::owned_plan(source, *input, bindings, &owner)?;
                None
            }
            (CoreOp::QueryReshape, args) => Some(Self::reshape_callback(
                source,
                args,
                call.result(),
                bindings,
                &owner,
            )?),
            _ => return None,
        };
        Some(Self {
            origin,
            operation: call.operation(),
            callback,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNED: &str = include_str!("../../../../benchmarks/traversatio_v/query-owned.flx");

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
    const STORED: &str = include_str!("../../../../benchmarks/query_aliases/stored-repeat.flx");
    const OPAQUE: &str = include_str!("../../../../benchmarks/query_aliases/opaque-formal.flx");
    const ESCAPED: &str = include_str!("../../../../benchmarks/query_aliases/opaque-returned.flx");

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
            |_| Some(FunctionId(0)),
        )
        .is_some()
    }

    #[test]
    fn opaque_formals_and_nonlocal_queries_are_not_owned_terminal_producers() {
        assert!(!terminal_owner(OPAQUE));
        assert!(!terminal_owner(ESCAPED));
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
