//! Closed strict-sequence traversal evidence. The present cohort admits only
//! concrete Optional/Result carriers and exactly owned unary callbacks.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TraversalSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) callback: FunctionId,
}

impl TraversalSite {
    pub(super) fn supports(op: CoreOp) -> bool {
        matches!(op, CoreOp::OptTraverse | CoreOp::ResTraverse)
    }

    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        bindings: &captura::CapturaBindings,
        owner: impl FnOnce(ExprId) -> Option<FunctionId>,
    ) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        let [callback, sequence] = call.operands() else {
            return None;
        };
        let operation = call.operation();
        let signature = &source.node(*callback).ty;
        let (Type::Fun(input, mapped), Type::Seq(item)) = (signature, &source.node(*sequence).ty)
        else {
            return None;
        };
        if call.lift().is_some() || input != item || scalar(input).is_none() {
            return None;
        }
        let (leaf, result) = match (operation, mapped.as_ref(), call.result()) {
            (CoreOp::OptTraverse, Type::Optional(leaf), Type::Optional(result)) => (leaf, result),
            (CoreOp::ResTraverse, Type::Result(leaf, failure), Type::Result(result, unchanged))
                if failure == unchanged && scalar(failure).is_some() =>
            {
                (leaf, result)
            }
            _ => return None,
        };
        if scalar(leaf).is_none() || !matches!(result.as_ref(), Type::Seq(item) if item == leaf) {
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
        Some(Self {
            origin,
            operation,
            callback: owner(flow.body)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = include_str!("../../../../tests/fixtures/traversal/owned-contextual.flx");

    #[test]
    fn proof_owns_checked_carrier_callback_and_completion() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let mut image = lower::islands(ir).unwrap();
        verify::module(ir, &image).unwrap();
        let find = |ima: &ExecutableModule, op| {
            ima.sites
                .iter()
                .enumerate()
                .find_map(|(index, site)| match site.callee {
                    Callee::Traversal(proof) if proof.operation == op => Some((index, proof)),
                    _ => None,
                })
                .unwrap()
        };
        let (index, optional) = find(&image, CoreOp::OptTraverse);
        let (_, result) = find(&image, CoreOp::ResTraverse);
        for malformed in [
            TraversalSite {
                operation: result.operation,
                ..optional
            },
            TraversalSite {
                callback: result.callback,
                ..optional
            },
            TraversalSite {
                origin: result.origin,
                ..optional
            },
        ] {
            image.sites[index].callee = Callee::Traversal(malformed);
            assert!(verify::module(ir, &image).is_err(), "{malformed:?}");
        }
        image.sites[index].callee = Callee::Traversal(optional);
        let (pc, dest) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, located)| match located.op {
                Instruction::Call { site, dest, .. } if site.0 as usize == index => {
                    Some((pc, dest))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(image.code[pc + 1].op, Instruction::Finish(dest));
        image.code[pc + 1].op = Instruction::Finish(Reg(u16::MAX));
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn callback_parameter_is_not_a_proven_local_traversal_owner() {
        let source = r#"
visit(f:n->?n,xs:[n]):?[n] := @>/ f xs
! =>
    0n
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = checked.execution_ir().program();
        let id = (0..source.arena.len())
            .map(ExprId)
            .find(|id| {
                ExecutionIr::from_prepared(source)
                    .kernel_call(*id)
                    .is_some_and(|site| site.operation() == CoreOp::OptTraverse)
            })
            .unwrap();
        assert!(TraversalSite::admit(
            source,
            id,
            &captura::CapturaBindings::new(source, true),
            |_| Some(FunctionId(0))
        )
        .is_none());
    }
}
