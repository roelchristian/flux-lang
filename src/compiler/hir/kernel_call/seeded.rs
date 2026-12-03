//! Static contract for a strict, seeded sequence reduction. A site names
//! precisely three HIR operands; it is not a capability to run a callback.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SeededMode {
    Fold,
    Scan,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SeededSite {
    pub(crate) origin: ExprId,
    pub(crate) operands: [ExprId; 3],
    pub(crate) mode: SeededMode,
}

pub(crate) struct SeededContract<'hir> {
    pub(crate) reducer: &'hir Type,
    pub(crate) accumulator: &'hir Type,
    pub(crate) item: &'hir Type,
    pub(crate) residual: &'hir Type,
    pub(crate) output: &'hir Type,
}

impl SeededSite {
    pub(crate) fn admit(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        Self::from_source(ir, origin).map(|(site, _)| site)
    }

    /// Same-mode signatures alone are insufficient. Bind the mode and exact
    /// original operand IDs to their authored expression before using them.
    pub(crate) fn contract(self, ir: ExecutionIr<'_>) -> Option<SeededContract<'_>> {
        let (site, contract) = Self::from_source(ir, self.origin)?;
        (site == self).then_some(contract)
    }

    fn from_source(ir: ExecutionIr<'_>, origin: ExprId) -> Option<(Self, SeededContract<'_>)> {
        let call = ir.kernel_call(origin)?;
        let mode = match call.operation() {
            CoreOp::Fold => SeededMode::Fold,
            CoreOp::Scan => SeededMode::Scan,
            _ => return None,
        };
        if call.lift().is_some() || call.schema().is_some() || call.result() != &call.source.ty {
            return None;
        }
        let &[callback, seed, source] = call.operands() else {
            return None;
        };
        let program = ir.program();
        let reducer = &program.arena.get(callback.0)?.ty;
        // Finishing an operand specializes callable evidence in its lexical
        // frame. Replaying raw open types at a native callback boundary would
        // compare different instances. This cohort only owns closed contracts.
        if reducer.find_map(Type::variable_id).is_some() {
            return None;
        }
        let accumulator = &program.arena.get(seed.0)?.ty;
        let Type::Seq(item) = &program.arena.get(source.0)?.ty else {
            return None;
        };
        let Type::Fun(first, residual) = reducer else {
            return None;
        };
        let Type::Fun(second, output) = residual.as_ref() else {
            return None;
        };
        if first.as_ref() != accumulator || second != item || output.as_ref() != accumulator {
            return None;
        }
        let output = call.result();
        match mode {
            SeededMode::Fold if output != accumulator => return None,
            SeededMode::Scan if !matches!(output, Type::Seq(inner) if inner.as_ref() == accumulator) =>
            {
                return None;
            }
            _ => {}
        }
        Some((
            Self {
                origin,
                operands: [callback, seed, source],
                mode,
            },
            SeededContract {
                reducer,
                accumulator,
                item,
                residual,
                output,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        parser::parse,
        semantic::{prepare, Mode},
    };

    #[test]
    fn seeded_site_ties_same_typed_operands_mode_and_result_to_source() {
        let source = r#"
subtract(a:z, item:n):z := - a (:z item)
reduce(a:z, item:n):z := + a (:z item)
fold := /: subtract 10z [1n 2n]
scan := \: reduce 10z [1n 2n]
"#;
        let syntax = parse(source).unwrap();
        let checked = prepare(&syntax, Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let by_mode = |mode| {
            (0..ir.program().arena.len())
                .filter_map(|index| SeededSite::admit(ir, ExprId(index)))
                .find(|site| site.mode == mode)
                .expect("authored seeded sequence call")
        };
        let fold = by_mode(SeededMode::Fold);
        let scan = by_mode(SeededMode::Scan);
        for site in [fold, scan] {
            let contract = site.contract(ir).unwrap();
            assert_eq!(*contract.accumulator, Type::Prim(Prim::Z));
            assert_eq!(*contract.item, Type::Prim(Prim::N));
            let Type::Fun(seed, tail) = contract.reducer else {
                panic!("missing curried reducer");
            };
            assert_eq!(seed.as_ref(), contract.accumulator);
            assert_eq!(tail.as_ref(), contract.residual);
            match site.mode {
                SeededMode::Fold => assert_eq!(contract.output, contract.accumulator),
                SeededMode::Scan => assert!(
                    matches!(contract.output, Type::Seq(a) if a.as_ref() == contract.accumulator)
                ),
            }
        }
        let mut wrong = fold;
        wrong.operands[0] = scan.operands[0]; // exact type, wrong definition
        assert!(wrong.contract(ir).is_none());
        wrong = fold;
        wrong.operands.swap(1, 2);
        assert!(wrong.contract(ir).is_none());
        wrong = fold;
        wrong.mode = SeededMode::Scan;
        assert!(wrong.contract(ir).is_none());
        wrong = fold;
        wrong.origin = scan.origin;
        assert!(wrong.contract(ir).is_none());
        assert!(SeededSite::admit(ir, ExprId(usize::MAX)).is_none());
    }

    #[test]
    fn a_dense_reduction_is_not_a_strict_sequence_site() {
        let syntax = parse("sub(a:z, item:z):z := - a item\nx := /: sub 0z [|1z 2z]\n").unwrap();
        let checked = prepare(&syntax, Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let reduction = (0..ir.program().arena.len())
            .map(ExprId)
            .find(|&id| {
                ir.kernel_call(id)
                    .is_some_and(|c| c.operation() == CoreOp::Fold)
            })
            .expect("authored dense fold");
        assert!(SeededSite::admit(ir, reduction).is_none());
    }
}
