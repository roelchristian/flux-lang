//! Exact named producer of a retained Sort key and its remaining query arrow.
use super::*;

#[derive(Clone, Copy)]
pub(in crate::compiler::hir::executable::empty_query) struct SortFactory {
    pub(in crate::compiler::hir::executable::empty_query) call: ExprId,
    pub(in crate::compiler::hir::executable::empty_query) body: ExprId,
}

pub(super) fn admit(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<SortFactory> {
    let node = source.node(origin);
    let ExprKind::Call(Target::Symbol(symbol), args) = &node.kind else {
        return None;
    };
    let body = bindings.callable_body(*symbol)?;
    let descriptor = source.callable_descriptor(body)?;
    let returned = source.node(body);
    let ExprKind::Call(Target::Builtin(CoreOp::Apply), operands) = &returned.kind else {
        return None;
    };
    let [reference, _] = operands.as_slice() else {
        return None;
    };
    (matches!(
        source.node(*reference).kind,
        ExprKind::Reference(Target::Builtin(CoreOp::QuerySort))
    ) && !descriptor.formals.is_empty()
        && descriptor.formals.len() == args.len()
        && descriptor.shape_contract.is_none()
        && matches!(returned.ty, Type::Fun(..))
        && returned.ty.find_map(Type::variable_id).is_some()
        && signature_instance_in(Some(source), &returned.ty, &node.ty)
        && table_operand::checked_arguments_with(
            source,
            origin,
            &descriptor.declared,
            args,
            |_, operand| source.node(operand).ty.frame_free(),
        ))
    .then_some(SortFactory { call: origin, body })
}

pub(super) fn checked_key(source: &HirProgram, authored: &Type, input: &Type) -> Option<Type> {
    let Type::Fun(row, key) = authored else {
        return None;
    };
    let input = input.query_row()?;
    (input.find_map(Type::variable_id).is_some()
        && signature_instance_in(Some(source), row, input)
        && signature_instance_in(Some(source), input, row))
    .then(|| Type::Fun(Box::new(input.clone()), key.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returned_sort_prefix_requires_its_own_reference() {
        let source = r#"<< df
<< query
make(unit:()):#.{id:z,hole:?~a} := #[.{id := 1z, hole := ?0}]
key(row:.{id:z,hole:?~a}):z := .id row
first(unit:()):b -> query[.{id:z,hole:?~a}] -> query[.{id:z,hole:?~a}] := @ &query.sort &key
second(unit:()):b -> query[.{id:z,hole:?~a}] -> query[.{id:z,hole:?~a}] := @ &query.sort &key
!^ =>
    plan := query.from (make ())
    left := @@ (first ()) (0b, plan)
    right := @@ (second ()) (1b, plan)
    ! print (.id (query.run left), .id (query.run right))
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image =
            lower::actions_with_seeded_choices(ir).expect("verified returned Sort prefixes");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let factories: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, site)| Some((index, site.native_prefix_return?)))
            .collect();
        let &[(first, left), (_, right)] = factories.as_slice() else {
            panic!("expected two verified prefix producers");
        };
        assert_ne!(left, right);
        image.sites[first].native_prefix_return = Some(right);
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());
    }
}
