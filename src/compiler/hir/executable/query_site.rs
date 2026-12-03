//! Exact HIR-origin proof for one query barrier and its strict terminal.
//! Owned terminal calls cannot accept an opaque, previously stored plan.
use super::super::kernel_call::native_whole_type;
use super::*;

pub(crate) const QUERY_DEMAND_PLAN_LIMIT: usize = 24;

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

    fn inline_plan(
        source: &HirProgram,
        mut id: ExprId,
        bindings: &captura::CapturaBindings,
        owner: &impl Fn(ExprId) -> Option<FunctionId>,
    ) -> Option<()> {
        let ir = ExecutionIr::from_prepared(source);
        for _ in 0..QUERY_DEMAND_PLAN_LIMIT {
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
        None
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
                Self::inline_plan(source, *input, bindings, &owner)?;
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

    #[test]
    fn opaque_plan_is_not_an_owned_query_terminal() {
        let opaque = OWNED.replace(
            "query.run (query.limit 1n (query.reshape &checked (query.from input)))",
            "staged := query.limit 1n (query.reshape &checked (query.from input))\n    query.run staged",
        );
        let syntax = crate::parser::parse(&opaque).unwrap();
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
        assert!(QuerySite::admit(
            source,
            terminal,
            &captura::CapturaBindings::new(source, true),
            |_| Some(FunctionId(0))
        )
        .is_none());
    }
}
