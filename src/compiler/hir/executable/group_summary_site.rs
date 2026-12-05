//! Source and signature witnesses for the eager grouped reducers.
use super::*;
use crate::types::Class;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct GroupSummarySite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl GroupSummarySite {
    pub(super) fn arity(self) -> usize {
        crate::builtins::for_operation(self.operation)
            .expect("grouped reducer in registry")
            .arity
    }

    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        owner: Option<Origin>,
    ) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let site = Self {
            origin,
            operation: call.operation(),
        };
        if !site.operation.grouped_summary()
            || call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
            || call.operands().len() != site.arity()
            || call.schema() != Some(&source.instance_schema(call.result())?)
        {
            return None;
        }
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &source.node(*id).ty)
            .collect();
        Self::checked_signature(
            site.operation,
            &inputs,
            call.result(),
            owner.and_then(|owner| owner.definition(source)),
        )
        .then_some(site)
    }

    pub(super) fn checked_signature(
        operation: CoreOp,
        inputs: &[&Type],
        output: &Type,
        owner: Option<&Definition>,
    ) -> bool {
        use CoreOp::*;
        let (Some((Type::Table(row), selectors)), Type::Table(result)) =
            (inputs.split_last(), output)
        else {
            return false;
        };
        let Type::Record(result) = result.as_ref() else {
            return false;
        };
        let [(key_label, key_type), (value_label, value_type)] = result.fields.as_slice() else {
            return false;
        };
        if result.tail.is_some() || key_label != "key" || value_label != "value" {
            return false;
        }
        let proves = |class, ty| scalar_evidence::structural_class(class, ty, owner);
        let callback_result = |index: usize| match *selectors.get(index)? {
            Type::Fun(input, output) if equivalent_type(input, row) => Some(output.as_ref()),
            _ => None,
        };
        let key = usize::from(operation == GroupQuantile);
        let Some(selector) = callback_result(key) else {
            return false;
        };
        if !equivalent_type(selector, key_type) || !proves(Class::Hash, selector) {
            return false;
        }
        let natural = Type::Prim(Prim::N);
        if operation == GroupCount {
            return *value_type == natural;
        }
        let Some(sample) = callback_result(key + 1) else {
            return false;
        };
        if !crate::types::admissible_owned_type(sample) {
            return false;
        }
        let bool_type = Type::Prim(Prim::B);
        let real = Type::Prim(Prim::R);
        let optional = |ty| Type::Optional(Box::new(ty));
        let numeric = || proves(Class::Num, sample) && proves(Class::Ord, sample);
        match operation {
            GroupDistinctCount => proves(Class::Hash, sample) && *value_type == natural,
            GroupFirst | GroupLast => equivalent_type(sample, value_type),
            GroupMin | GroupMax => {
                proves(Class::Ord, sample) && equivalent_type(sample, value_type)
            }
            GroupAll | GroupAny => *sample == bool_type && *value_type == bool_type,
            GroupSum | GroupProduct => numeric() && equivalent_type(sample, value_type),
            GroupMean | GroupMedian | GroupQuantile | GroupVariance | GroupCov | GroupSd
            | GroupCor => {
                let paired = matches!(operation, GroupCov | GroupCor);
                if !numeric()
                    || paired
                        && !callback_result(2).is_some_and(|other| equivalent_type(sample, other))
                {
                    return false;
                }
                if matches!(operation, GroupSd | GroupCor) {
                    *value_type == optional(real)
                } else {
                    let quotient = if *sample == real {
                        real
                    } else if proves(Class::Exact, sample) {
                        Type::Prim(Prim::Q)
                    } else {
                        return false;
                    };
                    (operation != GroupQuantile || *selectors[0] == quotient)
                        && *value_type == optional(quotient)
                }
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_summaries_reject_foreign_callback_and_layout() {
        let syntax = crate::parser::parse(
            "<< df\nt := #: .{k:=[1z], x:=[2z]}\n!^ =>\n    ! print (df.covby &.k &.x &.x t)",
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .find_map(|id| GroupSummarySite::admit(source, ExprId(id), None))
            .unwrap();
        let ExprKind::Call(_, operands) = &source.node(site.origin).kind else {
            unreachable!();
        };
        let mut forged = source.clone();
        let Type::Fun(_, sample) = &mut forged.arena[operands[2].0].ty else {
            unreachable!();
        };
        **sample = Type::Prim(Prim::R);
        assert!(GroupSummarySite::admit(&forged, site.origin, None).is_none());
        let mut forged = source.clone();
        forged.arena[site.origin.0].table_schema = None;
        assert!(GroupSummarySite::admit(&forged, site.origin, None).is_none());
    }
}
