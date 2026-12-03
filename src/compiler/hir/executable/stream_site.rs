//! Closed, source-owned stream plan cohort. A stored stream value alone is
//! not proof that its deferred callbacks belong to this executable image.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StreamSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) callback: Option<FunctionId>,
}

impl StreamSite {
    pub(super) fn can_stage(op: CoreOp) -> bool {
        matches!(
            op,
            CoreOp::StreamMap
                | CoreOp::StreamFilter
                | CoreOp::StreamTakeWhile
                | CoreOp::StreamFrom
                | CoreOp::StreamDrop
                | CoreOp::StreamCollect
        )
    }

    fn callback(
        source: &HirProgram,
        op: CoreOp,
        args: &[ExprId],
        element: &Type,
        bindings: &super::captura::CapturaBindings,
        owner: &impl Fn(ExprId) -> Option<FunctionId>,
    ) -> Option<FunctionId> {
        let [callback, child] = args else {
            return None;
        };
        let signature = &source.node(*callback).ty;
        let Type::Fun(input, output) = signature else {
            return None;
        };
        if scalar(input).is_none()
            || source.node(*child).ty.stream_element()? != input.as_ref()
            || if op == CoreOp::StreamMap {
                output.as_ref() != element
            } else {
                output.as_ref() != &Type::Prim(Prim::B) || input.as_ref() != element
            }
        {
            return None;
        }
        let flow = bindings.flow(source, *callback)?;
        let descriptor = source.callable_descriptor(flow.body)?;
        if flow.arity != 1
            || flow.bound != 0
            || &descriptor.declared != signature
            || descriptor.shape_contract.is_some()
        {
            return None;
        }
        owner(flow.body)
    }

    fn owned_plan(
        source: &HirProgram,
        mut node: ExprId,
        bindings: &super::captura::CapturaBindings,
        owner: &impl Fn(ExprId) -> Option<FunctionId>,
    ) -> Option<()> {
        for _ in 0..MAX_DEPTH {
            let authored = source.arena.get(node.0)?;
            let element = authored.ty.stream_element()?;
            scalar(element)?;
            let call = ExecutionIr::from_prepared(source).kernel_call(node)?;
            if call.lift().is_some() {
                return None;
            }
            let args = call.operands();
            match (call.operation(), args) {
                (CoreOp::StreamRange | CoreOp::StreamRepeat, _) => {
                    return super::super::NativeKernelSite::admit(
                        ExecutionIr::from_prepared(source),
                        node,
                    )
                    .map(drop);
                }
                (CoreOp::StreamFrom, [values])
                    if matches!(&source.node(*values).ty, Type::Seq(item)
                        if item.as_ref() == element) =>
                {
                    return Some(())
                }
                (CoreOp::StreamTake | CoreOp::StreamDrop, [count, child])
                    if source.node(*count).ty == Type::Prim(Prim::N)
                        && source.node(*child).ty == authored.ty =>
                {
                    node = *child;
                }
                (
                    op @ (CoreOp::StreamMap | CoreOp::StreamFilter | CoreOp::StreamTakeWhile),
                    [_, child],
                ) => {
                    Self::callback(source, op, args, element, bindings, owner)?;
                    node = *child;
                }
                _ => return None,
            }
        }
        None
    }

    pub(super) fn admit(
        source: &HirProgram,
        id: ExprId,
        bindings: &super::captura::CapturaBindings,
        owner: impl Fn(ExprId) -> Option<FunctionId>,
    ) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(id)?;
        if call.lift().is_some() || !Self::can_stage(call.operation()) {
            return None;
        }
        let callback = match (call.operation(), call.operands()) {
            (CoreOp::StreamCollect, [plan]) => {
                let Type::Seq(result) = call.result() else {
                    return None;
                };
                if source.node(*plan).ty.stream_element()? != result.as_ref() {
                    return None;
                }
                Self::owned_plan(source, *plan, bindings, &owner)?;
                None
            }
            (CoreOp::StreamFrom | CoreOp::StreamDrop, _) => {
                Self::owned_plan(source, id, bindings, &owner)?;
                None
            }
            (op, args) => {
                let element = call.result().stream_element()?;
                scalar(element)?;
                Some(Self::callback(source, op, args, element, bindings, &owner)?)
            }
        };
        Some(Self {
            origin: id,
            operation: call.operation(),
            callback,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn even_a_callback_free_collect_cannot_be_downgraded_to_a_legacy_terminal() {
        let source = r#"
<< "stream"
load(k:n):[n] := stream.collect (stream.range k 2n)
! =>
    0n
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let mut image = lower::islands(ir).unwrap();
        verify::module(ir, &image).unwrap();
        let site = image
            .sites
            .iter_mut()
            .find(|site| matches!(site.callee, Callee::Stream(_)))
            .unwrap();
        let Callee::Stream(proof) = site.callee else {
            unreachable!()
        };
        assert_eq!(proof.operation, CoreOp::StreamCollect);
        assert!(proof.callback.is_none());
        site.callee =
            Callee::Native(super::super::super::NativeKernelSite::admit(ir, proof.origin).unwrap());
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn owning_the_stream_terminal_requires_the_authored_callback_and_finish() {
        let source = include_str!("../../../../benchmarks/traversatio_v/owned-linear.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let mut image = lower::islands(ir).unwrap();
        verify::module(ir, &image).unwrap();
        let find = |image: &ExecutableModule, op| {
            image
                .sites
                .iter()
                .enumerate()
                .find_map(|(idx, call)| match call.callee {
                    Callee::Stream(stream) if stream.operation == op => Some((idx, stream)),
                    _ => None,
                })
                .expect("admitted stream descriptor")
        };
        let (map, mapper) = find(&image, CoreOp::StreamMap);
        let (_, predicate) = find(&image, CoreOp::StreamTakeWhile);
        let (collect, terminal) = find(&image, CoreOp::StreamCollect);
        image.sites[map].callee = Callee::Stream(StreamSite {
            callback: predicate.callback,
            ..mapper
        });
        assert!(verify::module(ir, &image).is_err());
        image.sites[map].callee = Callee::Stream(mapper);
        image.sites[collect].callee = Callee::Stream(StreamSite {
            origin: mapper.origin,
            ..terminal
        });
        assert!(verify::module(ir, &image).is_err());
        let old = super::super::super::NativeKernelSite::admit(ir, terminal.origin).unwrap();
        image.sites[collect].callee = Callee::Native(old);
        assert!(verify::module(ir, &image).is_err());
        image.sites[collect].callee = Callee::Stream(terminal);
        let (pc, dest) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, instruction)| match instruction.op {
                Instruction::Call { site, dest, .. } if site.0 as usize == collect => {
                    Some((pc, dest))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(image.code[pc + 1].op, Instruction::Finish(dest));
        image.code[pc + 1].op = Instruction::Finish(Reg(u16::MAX));
        assert!(verify::module(ir, &image).is_err());
        image.code[pc + 1].op = Instruction::Finish(dest);
        verify::module(ir, &image).unwrap();
    }
}
