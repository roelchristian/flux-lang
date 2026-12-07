//! Exact Limit application to a fully evaluated literal count and query pair.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmptyQueryTupleLimit {
    pub(crate) reference: ExprId,
    pub(crate) bundle: ExprId,
    pub(crate) input: ExprId,
}

impl EmptyQueryApplication {
    pub(in crate::compiler::hir::executable) fn accepts_callee(self, callee: Callee) -> bool {
        match self {
            Self::TupleLimit(_) => {
                matches!(callee, Callee::StagedTuple(plan) if plan.is_dynamic_pair())
            }
            Self::Suffix(proof) => match callee {
                Callee::Indirect => proof.width == 1 && proof.bundle.is_none(),
                Callee::StagedTuple(TuplePlan::Dynamic { width }) => {
                    width == u16::from(proof.width)
                        && (2..=3).contains(&width)
                        && proof.bundle.is_some()
                }
                _ => false,
            },
            _ => matches!(callee, Callee::Indirect),
        }
    }
}

pub(super) fn admit(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<EmptyQueryTupleLimit> {
    let node = source.node(origin);
    let ExprKind::Call(Target::Builtin(CoreOp::ApplyTuple), args) = &node.kind else {
        return None;
    };
    let &[mut reference, bundle] = args.as_slice() else {
        return None;
    };
    let tuple = source.node(bundle);
    let (ExprKind::Tuple(items), Type::Tuple(types)) = (&tuple.kind, &tuple.ty) else {
        return None;
    };
    let ([count, input], [count_type, input_type]) = (items.as_slice(), types.as_slice()) else {
        return None;
    };
    let signature = &source.node(reference).ty;
    let Type::Fun(count_formal, residual) = signature else {
        return None;
    };
    let Type::Fun(plan, output) = residual.as_ref() else {
        return None;
    };
    let natural = Type::Prim(Prim::N);
    if node.lift_mode.is_some()
        || node.callee_type.is_some()
        || !matches!(&node.evidence, Some(Operation::Builtin(name)) if name == "@@")
        || node.table_schema != source.instance_schema(&node.ty)
        || tuple.lift_mode.is_some()
        || tuple.callee_type.is_some()
        || tuple.table_schema.is_some()
        || **count_formal != natural
        || *count_type != natural
        || source.node(*count).ty != natural
        || !fixed_query_in(source, &node.ty)
        || !equivalent_type(plan, input_type)
        || !equivalent_type(input_type, &source.node(*input).ty)
        || !equivalent_type(plan, output)
        || !equivalent_type(output, &node.ty)
    {
        return None;
    }
    for _ in 0..32 {
        let node = source.node(reference);
        match node.kind {
            ExprKind::Reference(Target::Builtin(CoreOp::QueryLimit)) => {
                return (node.lift_mode.is_none()
                    && node.callee_type.is_none()
                    && node.table_schema == source.instance_schema(&node.ty)
                    && signature_instance_in(Some(source), &node.ty, signature))
                .then_some(EmptyQueryTupleLimit {
                    reference,
                    bundle,
                    input: *input,
                });
            }
            ExprKind::Load(symbol) => reference = bindings.immutable_value(symbol)?,
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuple_limit_requires_its_exact_bundle() {
        let syntax = crate::parser::parse(
            r#"<< df
<< query
empty(unit:()):#.{tag:s,value:~t} := #[]
!^ =>
    clip := &query.limit
    source := query.from (empty ())
    ! print (df.schema (query.run (@@ clip (2n, source))))
    ! print (df.schema (query.run (@@ clip (4n, source))))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image =
            lower::actions_with_seeded_choices(ir).expect("verified tuple Limit applications");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let sites: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(slot, site)| match site.empty_query_application {
                Some(EmptyQueryApplication::TupleLimit(proof)) => {
                    assert!(
                        matches!(site.callee, Callee::StagedTuple(plan) if plan.is_dynamic_pair())
                    );
                    Some((slot, proof))
                }
                _ => None,
            })
            .collect();
        let &[(first_slot, first), (_, second)] = sites.as_slice() else {
            panic!("expected two verified tuple applications");
        };
        assert_eq!(first.reference, second.reference);
        assert_ne!(first.bundle, second.bundle);
        image.sites[first_slot].empty_query_application =
            Some(EmptyQueryApplication::TupleLimit(second));
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());
    }
}
