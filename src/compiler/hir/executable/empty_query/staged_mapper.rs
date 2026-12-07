//! Exact unary applications that retain a checked query mapper and input plan.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmptyQueryMapperApplication {
    pub(crate) prefix: ExprId,
    pub(crate) reference: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) mapper_operand: ExprId,
    pub(crate) mapper: EmptyQueryMapper,
}

impl EmptyQueryMapperApplication {
    pub(crate) fn admits_signature(
        self,
        program: &HirProgram,
        mapper: &Type,
        input: &Type,
        output: &Type,
    ) -> bool {
        let (Some(input_row), Some(output_row), Type::Fun(parameter, result)) =
            (input.query_row(), output.query_row(), mapper)
        else {
            return false;
        };
        fixed_query_in(program, input)
            && fixed_query_in(program, output)
            && equivalent_type(parameter, input_row)
            && match self.operation {
                CoreOp::QuerySelect => equivalent_type(result, output_row),
                CoreOp::QueryFilter => {
                    **result == Type::Prim(Prim::B) && equivalent_type(input_row, output_row)
                }
                _ => false,
            }
    }

    pub(crate) fn operands(self, source: &HirProgram) -> Option<[ExprId; 2]> {
        let operands = unary_operands(source, self.prefix)?;
        (operands[1] == self.mapper_operand).then_some(operands)
    }
}

pub(super) struct StagedMapperCandidate {
    pub(super) input: ExprId,
    pub(super) mapper_reference: ExprId,
    pub(super) application: EmptyQueryMapperApplication,
}

pub(super) fn admit(
    ir: ExecutionIr<'_>,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<StagedMapperCandidate> {
    let source = ir.program();
    let [mut prefix, input] = unary_operands(source, origin)?;
    let signature = &source.node(prefix).ty;
    let Type::Fun(plan, output) = signature else {
        return None;
    };
    let node = source.node(origin);
    if !fixed_query_in(source, &node.ty)
        || !equivalent_type(plan, &source.node(input).ty)
        || !equivalent_type(output, &node.ty)
    {
        return None;
    }
    for _ in 0..32 {
        if matches!(source.node(prefix).kind, ExprKind::Load(_)) {
            prefix = alias_input(source, bindings, prefix)?;
            continue;
        }
        let checked = native_callable::checked_unary_core_reference(source, bindings, prefix)?;
        if !matches!(checked.operation, CoreOp::QuerySelect | CoreOp::QueryFilter)
            || !equivalent_type(checked.output, signature)
        {
            return None;
        }
        let (mapper_reference, mapper) = checked_mapper(source, bindings, checked.operand)?;
        let application = EmptyQueryMapperApplication {
            prefix,
            reference: checked.reference,
            operation: checked.operation,
            mapper_operand: checked.operand,
            mapper,
        };
        return application
            .admits_signature(source, checked.input, plan, output)
            .then_some(StagedMapperCandidate {
                input,
                mapper_reference,
                application,
            });
    }
    None
}

fn unary_operands(source: &HirProgram, origin: ExprId) -> Option<[ExprId; 2]> {
    let node = source.arena.get(origin.0)?;
    let ExprKind::Call(Target::Builtin(CoreOp::Apply), args) = &node.kind else {
        return None;
    };
    let &[callee, operand] = args.as_slice() else {
        return None;
    };
    (node.lift_mode.is_none()
        && node.callee_type.is_none()
        && matches!(&node.evidence, Some(Operation::Builtin(name)) if name == "@")
        && node.table_schema == source.instance_schema(&node.ty))
    .then_some([callee, operand])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_mapper_requires_its_exact_prefix() {
        let syntax = crate::parser::parse(
            r#"<< df
<< query
empty(unit:()):#.{tag:s,value:~t} := #[]
left(row:.{tag:s,value:~t}):.{label:s} := .{label := .tag row}
right(row:.{tag:s,value:~t}):.{label:s} := .{label := "right"}
!^ =>
    choose : (.{tag:s,value:~t} -> .{label:s}) -> query[.{tag:s,value:~t}] -> query[.{label:s}] := &query.select
    source := query.from (empty ())
    one := @ choose &left
    two := @ choose &right
    ! print (df.schema (query.run (@ one source)))
    ! print (df.schema (query.run (@ two source)))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified mapper stages");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let stages: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(slot, site)| match site.empty_query_application {
                Some(EmptyQueryApplication::Mapper(proof)) => {
                    assert!(matches!(site.callee, Callee::Indirect));
                    Some((slot, proof))
                }
                _ => None,
            })
            .collect();
        let &[(first_slot, first), (_, second)] = stages.as_slice() else {
            panic!("expected two verified mapper applications");
        };
        assert_eq!(first.reference, second.reference);
        assert_ne!(first.prefix, second.prefix);
        assert_ne!(first.mapper, second.mapper);
        image.sites[first_slot].empty_query_application =
            Some(EmptyQueryApplication::Mapper(second));
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());
    }
}
