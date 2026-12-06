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
        use CoreOp::*;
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
        {
            return None;
        }
        let (table, selectors) = call.operands().split_last()?;
        let (Type::Table(row), Type::Table(result)) = (&source.node(*table).ty, call.result())
        else {
            return None;
        };
        let Type::Record(result) = result.as_ref() else {
            return None;
        };
        let [(key_label, key_type), (value_label, value_type)] = result.fields.as_slice() else {
            return None;
        };
        if result.tail.is_some()
            || key_label != "key"
            || value_label != "value"
            || call.schema() != Some(&source.instance_schema(call.result())?)
        {
            return None;
        }
        let owner = owner.and_then(|owner| owner.definition(source));
        let proves = |class, ty| scalar_evidence::structural_class(class, ty, owner);
        let callback_result = |id: ExprId| match &source.node(id).ty {
            Type::Fun(input, output) if equivalent_type(input, row) => Some(output.as_ref()),
            _ => None,
        };
        let key = usize::from(site.operation == GroupQuantile);
        let selector = callback_result(selectors[key])?;
        if !equivalent_type(selector, key_type) || !proves(Class::Hash, selector) {
            return None;
        }
        let natural = Type::Prim(Prim::N);
        if site.operation == GroupCount {
            return (*value_type == natural).then_some(site);
        }
        let sample = callback_result(selectors[key + 1])?;
        if !crate::types::admissible_owned_type(sample) {
            return None;
        }
        let bool_type = Type::Prim(Prim::B);
        let real = Type::Prim(Prim::R);
        let optional = |ty| Type::Optional(Box::new(ty));
        let numeric = || proves(Class::Num, sample) && proves(Class::Ord, sample);
        let valid = match site.operation {
            GroupDistinctCount => proves(Class::Hash, sample) && *value_type == natural,
            GroupFirst | GroupLast => equivalent_type(sample, value_type),
            GroupMin | GroupMax => {
                proves(Class::Ord, sample) && equivalent_type(sample, value_type)
            }
            GroupAll | GroupAny => *sample == bool_type && *value_type == bool_type,
            GroupSum | GroupProduct => numeric() && equivalent_type(sample, value_type),
            GroupMean | GroupMedian | GroupQuantile | GroupVariance | GroupCov | GroupSd
            | GroupCor => {
                let paired = matches!(site.operation, GroupCov | GroupCor);
                if !numeric() || paired && !equivalent_type(sample, callback_result(selectors[2])?)
                {
                    return None;
                }
                if matches!(site.operation, GroupSd | GroupCor) {
                    *value_type == optional(real)
                } else {
                    let quotient = if *sample == real {
                        real
                    } else if proves(Class::Exact, sample) {
                        Type::Prim(Prim::Q)
                    } else {
                        return None;
                    };
                    (site.operation != GroupQuantile || source.node(selectors[0]).ty == quotient)
                        && *value_type == optional(quotient)
                }
            }
            _ => false,
        };
        valid.then_some(site)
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
