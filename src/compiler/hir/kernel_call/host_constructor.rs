//! Post-operand construction of a checked inert native host action.
use super::*;

impl NativeKernelSite {
    pub(crate) fn admit_host_constructor(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        if call.lift().is_some()
            || call.source.callee_type.is_some()
            || call.result() != &call.source.ty
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &ir.program().node(*id).ty)
            .collect();
        if !super::super::executable::NativeCallableContract::host_constructor(
            Some(ir.program()),
            call.operation(),
            &inputs,
            call.result(),
            true,
        ) {
            return None;
        }
        use CoreOp::*;
        let row = match call.operation() {
            CsvRead | ArrowRead | ParquetRead => {
                let Type::Action(result) = call.result() else {
                    return None;
                };
                let Type::Result(success, _) = result.as_ref() else {
                    return None;
                };
                if let Type::Table(row) = success.as_ref() {
                    Some((row.as_ref(), true))
                } else {
                    None
                }
            }
            CsvWrite | ArrowWrite | ParquetWrite => {
                let Type::Table(row) = inputs.get(1)? else {
                    return None;
                };
                Some((row.as_ref(), false))
            }
            _ => None,
        };
        match (row, call.schema()) {
            (None, schema) if matches!(call.operation(), ArrowFold | ArrowFoldUntil) => {
                if schema != ir.program().instance_schema(call.result()).as_ref() {
                    return None;
                }
            }
            (Some((row, _)), Some(schema))
                if tabular_transport::schema_matches_row(schema, row)
                    || ir.program().nominal_layout(row).as_deref() == Some(schema.as_ref()) => {}
            (Some((_, false)), None) | (None, None) => {}
            _ => return None,
        }
        Some(Self {
            origin,
            operation: call.operation(),
            family: KernelFamily::HostConstructor,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_constructor_certificate_rechecks_source_schema_owner_and_nullary_arity() {
        let source = r#"
<< io
<< csv
reading :: { id:z, label:s }
read(u:()):!(?s^ioerr) := io.readln
data(path:s):!(#.{id:z}^csverr) := csv.read path
nominal(path:s):!(#reading^csverr) := csv.read path
!^ =>
    ! print "unused"
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let mut checked = 0;
        for (index, node) in source.arena.iter().enumerate() {
            let ExprKind::Call(
                Target::Builtin(operation @ (CoreOp::ReadLine | CoreOp::CsvRead)),
                _,
            ) = &node.kind
            else {
                continue;
            };
            let origin = ExprId(index);
            let site = NativeKernelSite::admit_host_constructor(
                ExecutionIr::from_prepared(source),
                origin,
            )
            .unwrap();
            assert_eq!(site.operation, *operation);
            assert_eq!(site.family, KernelFamily::HostConstructor);
            checked += 1;
            let mut forged = source.clone();
            forged.arena[index].evidence = Some(Operation::Builtin("io.exists".into()));
            assert!(NativeKernelSite::admit_host_constructor(
                ExecutionIr::from_prepared(&forged),
                origin
            )
            .is_none());
            let mut forged = source.clone();
            let Type::Action(result) = &mut forged.arena[index].ty else {
                unreachable!()
            };
            let Type::Result(_, error) = result.as_mut() else {
                unreachable!()
            };
            let Type::Nominal(owner) = error.as_mut() else {
                unreachable!()
            };
            owner.id = 7;
            assert!(NativeKernelSite::admit_host_constructor(
                ExecutionIr::from_prepared(&forged),
                origin
            )
            .is_none());
            let mut forged = source.clone();
            forged.arena[index].lift_mode = Some(LiftMode::Scalar);
            assert!(NativeKernelSite::admit_host_constructor(
                ExecutionIr::from_prepared(&forged),
                origin
            )
            .is_none());
            if *operation == CoreOp::CsvRead {
                let mut forged = source.clone();
                forged.arena[index].table_schema = Some(Rc::new(TableSchema::Named(vec![(
                    "id".into(),
                    Type::Prim(Prim::B),
                )])));
                assert!(NativeKernelSite::admit_host_constructor(
                    ExecutionIr::from_prepared(&forged),
                    origin
                )
                .is_none());
            } else {
                let mut forged = source.clone();
                let ExprKind::Call(_, args) = &mut forged.arena[index].kind else {
                    unreachable!()
                };
                args.push(origin);
                assert!(NativeKernelSite::admit_host_constructor(
                    ExecutionIr::from_prepared(&forged),
                    origin
                )
                .is_none());
            }
        }
        assert_eq!(checked, 3);
    }

    #[test]
    fn typed_file_references_require_the_declared_nominal_layout() {
        use crate::hir::executable::NativeCallableContract;

        let source = r#"
<< csv
reading :: { id:z, label:s }
read/1 : s -> !(#reading^csverr) := &csv.read
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let program = prepared.hir();
        let reference = program
            .arena
            .iter()
            .find(|node| {
                matches!(
                    node.kind,
                    ExprKind::Reference(Target::Builtin(CoreOp::CsvRead))
                )
            })
            .unwrap();
        let layout = reference.table_schema.as_deref().unwrap();
        let TableSchema::Named(fields) = layout else {
            panic!("expected a named layout");
        };
        let reordered = TableSchema::Named(fields.iter().rev().cloned().collect());
        let admit = |layout| {
            NativeCallableContract::admit_reference(
                Some(program),
                CoreOp::CsvRead,
                &reference.ty,
                layout,
                false,
            )
        };
        assert_eq!(
            admit(Some(layout)),
            Some(NativeCallableContract::InertHostAction)
        );
        assert!(admit(Some(&reordered)).is_none());
        assert!(admit(None).is_none());
    }
}
