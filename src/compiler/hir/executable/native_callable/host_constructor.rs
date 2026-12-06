//! A saturated host constructor stores checked operands; it never performs
//! I/O. The separate VM force adapter owns grants and actual host execution.
use super::*;
use crate::HostCapability;
use std::borrow::Cow;

impl NativeCallableContract {
    pub(crate) fn host_constructor(
        program: Option<&HirProgram>,
        operation: CoreOp,
        inputs: &[&Type],
        output: &Type,
        template: bool,
    ) -> bool {
        let Some(spec) = crate::builtins::for_operation(operation) else {
            return false;
        };
        let Some(effect) = operation.native_host_effect() else {
            return false;
        };
        let folds_data = matches!(operation, CoreOp::ArrowFold | CoreOp::ArrowFoldUntil);
        let construction = if folds_data {
            CallbackBehavior::DeferredConstruction
        } else if effect.complete {
            CallbackBehavior::NoCallbacks
        } else {
            return false;
        };
        let contract = spec.execution_contract(inputs, output, None);
        if spec.availability != Availability::Runtime
            || spec.arity != inputs.len()
            || contract.effect != Effect::ConstructAction
            || contract.callbacks != construction
            || !passive_input(output, template)
            || !inputs.iter().all(|input| passive_input(input, template))
        {
            return false;
        }
        let Type::Action(result) = output else {
            return false;
        };
        let primitive = |ty: &Type, expected| *ty == Type::Prim(expected);
        let text = |ty: &&Type| primitive(ty, Prim::S);
        let texts = inputs.iter().all(text);
        let sequence_text = |ty: &Type| matches!(ty, Type::Seq(item) if primitive(item, Prim::S));
        let optional_text =
            |ty: &Type| matches!(ty, Type::Optional(item) if primitive(item, Prim::S));
        match operation {
            CoreOp::SysArgs => {
                return inputs.is_empty()
                    && effect.guard == HostCapability::Arguments
                    && sequence_text(result);
            }
            CoreOp::SysPid => {
                return inputs.is_empty()
                    && effect.guard == HostCapability::ProcessId
                    && primitive(result, Prim::N);
            }
            _ => {}
        }
        let Type::Result(success, error) = result.as_ref() else {
            return false;
        };
        let standard = |name| {
            matches!(error.as_ref(), Type::Nominal(owner)
            if owner.name == name && Some(owner.id) == crate::standard_errors::owner_id(name))
        };
        use CoreOp::*;
        match operation {
            IoPrint => {
                inputs.len() == 1
                    && effect.guard == HostCapability::ConsoleOutput
                    && standard("ioerr")
                    && primitive(success, Prim::Unit)
            }
            IoRead => {
                texts
                    && inputs.len() == 1
                    && effect.guard == HostCapability::FileRead
                    && standard("ioerr")
                    && primitive(success, Prim::S)
            }
            IoExists => {
                texts
                    && inputs.len() == 1
                    && effect.guard == HostCapability::FileRead
                    && standard("ioerr")
                    && primitive(success, Prim::B)
            }
            IoWrite => {
                texts
                    && inputs.len() == 2
                    && effect.guard == HostCapability::FileWrite
                    && standard("ioerr")
                    && primitive(success, Prim::Unit)
            }
            ReadLine => {
                inputs.is_empty()
                    && effect.guard == HostCapability::ConsoleInput
                    && standard("ioerr")
                    && optional_text(success)
            }
            FsList => {
                texts
                    && inputs.len() == 1
                    && effect.guard == HostCapability::FileRead
                    && standard("ioerr")
                    && sequence_text(success)
            }
            FsMkdir => {
                texts
                    && inputs.len() == 1
                    && effect.guard == HostCapability::FileWrite
                    && standard("ioerr")
                    && primitive(success, Prim::Unit)
            }
            SysEnv => {
                texts
                    && inputs.len() == 1
                    && effect.guard == HostCapability::Environment
                    && standard("ioerr")
                    && optional_text(success)
            }
            ClockNow => {
                inputs.is_empty()
                    && effect.guard == HostCapability::Clock
                    && standard("ioerr")
                    && primitive(success, Prim::Z)
            }
            ClockMonotonic => {
                inputs.is_empty()
                    && effect.guard == HostCapability::Clock
                    && standard("ioerr")
                    && primitive(success, Prim::N)
            }
            CsvRead => {
                inputs.len() == 1
                    && text(&inputs[0])
                    && effect.guard == HostCapability::FileRead
                    && standard("csverr")
                    && (csv_table(program, success)
                        || matches!(success.as_ref(), Type::Seq(row) if sequence_text(row)))
            }
            CsvWrite => {
                inputs.len() == 2
                    && text(&inputs[0])
                    && csv_table(program, inputs[1])
                    && effect.guard == HostCapability::FileWrite
                    && standard("csverr")
                    && primitive(success, Prim::Unit)
            }
            ArrowRead | ParquetRead => {
                inputs.len() == 1
                    && text(&inputs[0])
                    && effect.guard == HostCapability::FileRead
                    && standard("dataerr")
                    && named_table_row(program, success).is_some()
            }
            ArrowWrite | ParquetWrite => {
                inputs.len() == 2
                    && text(&inputs[0])
                    && named_table_row(program, inputs[1]).is_some()
                    && effect.guard == HostCapability::FileWrite
                    && standard("dataerr")
                    && primitive(success, Prim::Unit)
            }
            ArrowFold | ArrowFoldUntil => {
                let [Type::Prim(Prim::S), seed, Type::Fun(accumulator, tail)] = inputs else {
                    return false;
                };
                let Type::Fun(batch, step) = tail.as_ref() else {
                    return false;
                };
                let next = if operation == ArrowFoldUntil {
                    let Type::Tuple(items) = step.as_ref() else {
                        return false;
                    };
                    let [next, Type::Prim(Prim::B)] = items.as_slice() else {
                        return false;
                    };
                    next
                } else {
                    step.as_ref()
                };
                effect.guard == HostCapability::FileRead
                    && standard("dataerr")
                    && arrow_batch(program, batch, operation == ArrowFoldUntil)
                    && equivalent_type(seed, accumulator)
                    && equivalent_type(seed, next)
                    && equivalent_type(seed, success)
            }
            _ => false,
        }
    }
}

fn arrow_batch(program: Option<&HirProgram>, batch: &Type, until: bool) -> bool {
    let Type::Table(row) = batch else {
        return false;
    };
    if let Some(program) = program {
        return program.instance_schema(batch).is_some_and(|schema| {
            !until || matches!(schema.as_ref(), crate::hir::TableSchema::Named(fields) if !fields.is_empty())
        });
    }
    // Template instantiation may lack nominal layouts. The source-bound
    // or live callable check resolves the actual batch schema.
    match row.as_ref() {
        Type::Record(row) => row.tail.is_none() && (!until || !row.fields.is_empty()),
        Type::Tuple(_) => !until,
        row => row.nominal_parts().is_some(),
    }
}

fn named_table_row<'a>(
    program: Option<&HirProgram>,
    ty: &'a Type,
) -> Option<Cow<'a, crate::types::Row>> {
    let Type::Table(row) = ty else {
        return None;
    };
    let row = match row.as_ref() {
        Type::Record(row) => Cow::Borrowed(row),
        row => Cow::Owned(program?.nominal_row(row)?),
    };
    (row.tail.is_none() && !row.fields.is_empty()).then_some(row)
}

fn csv_table(program: Option<&HirProgram>, ty: &Type) -> bool {
    named_table_row(program, ty).is_some_and(|row| {
        row.fields.iter().all(|(_, ty)| {
            let ty = match ty {
                Type::Optional(item) => item.as_ref(),
                ty => ty,
            };
            matches!(
                ty,
                Type::Prim(
                    Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R | Prim::B | Prim::S | Prim::C
                )
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{NominalId, Row};

    fn standard(name: &str) -> Type {
        Type::Nominal(NominalId {
            id: crate::standard_errors::owner_id(name).unwrap(),
            name: name.into(),
        })
    }
    fn action(value: Type) -> Type {
        Type::Action(Box::new(value))
    }
    fn outcome(value: Type, error: &str) -> Type {
        action(Type::Result(Box::new(value), Box::new(standard(error))))
    }

    #[test]
    fn arrow_fold_constructor_requires_the_batch_and_accumulator_equations() {
        let z = Type::Prim(Prim::Z);
        let b = Type::Prim(Prim::B);
        let path = Type::Prim(Prim::S);
        let table = Type::Table(Box::new(Type::Record(Row {
            fields: vec![("id".into(), z.clone())],
            tail: None,
        })));
        let step = |batch: &Type, output: Type| {
            Type::Fun(
                Box::new(z.clone()),
                Box::new(Type::Fun(Box::new(batch.clone()), Box::new(output))),
            )
        };
        let result = outcome(z.clone(), "dataerr");
        let continuation = Type::Tuple(vec![z.clone(), b.clone()]);
        for (operation, callback, success, admitted) in [
            (CoreOp::ArrowFold, step(&table, z.clone()), &result, true),
            (
                CoreOp::ArrowFoldUntil,
                step(&table, continuation.clone()),
                &result,
                true,
            ),
            (
                CoreOp::ArrowFold,
                step(&table, continuation),
                &result,
                false,
            ),
            (
                CoreOp::ArrowFoldUntil,
                step(&table, Type::Tuple(vec![z.clone(), path.clone()])),
                &result,
                false,
            ),
            (CoreOp::ArrowFold, step(&b, z.clone()), &result, false),
            (CoreOp::ArrowFold, step(&table, b.clone()), &result, false),
            (
                CoreOp::ArrowFold,
                step(&table, z.clone()),
                &outcome(z.clone(), "ioerr"),
                false,
            ),
        ] {
            assert_eq!(
                NativeCallableContract::host_constructor(
                    None,
                    operation,
                    &[&path, &z, &callback],
                    success,
                    false,
                ),
                admitted
            );
        }
    }

    #[test]
    fn host_constructor_signatures_preserve_arity_result_identity_and_no_callback_boundary() {
        let s = Type::Prim(Prim::S);
        let unit = Type::Prim(Prim::Unit);
        let strings = Type::Seq(Box::new(s.clone()));
        let optional = Type::Optional(Box::new(s.clone()));
        let table = Type::Table(Box::new(Type::Record(Row {
            fields: vec![("id".into(), Type::Prim(Prim::Z))],
            tail: None,
        })));
        use CoreOp::*;
        let cases = [
            (
                IoPrint,
                vec![Type::Nominal(NominalId {
                    id: 7,
                    name: "payload".into(),
                })],
                outcome(unit.clone(), "ioerr"),
            ),
            (IoRead, vec![s.clone()], outcome(s.clone(), "ioerr")),
            (
                IoExists,
                vec![s.clone()],
                outcome(Type::Prim(Prim::B), "ioerr"),
            ),
            (
                IoWrite,
                vec![s.clone(), s.clone()],
                outcome(unit.clone(), "ioerr"),
            ),
            (ReadLine, vec![], outcome(optional.clone(), "ioerr")),
            (FsList, vec![s.clone()], outcome(strings.clone(), "ioerr")),
            (FsMkdir, vec![s.clone()], outcome(unit.clone(), "ioerr")),
            (SysEnv, vec![s.clone()], outcome(optional, "ioerr")),
            (SysArgs, vec![], action(strings.clone())),
            (SysPid, vec![], action(Type::Prim(Prim::N))),
            (ClockNow, vec![], outcome(Type::Prim(Prim::Z), "ioerr")),
            (
                ClockMonotonic,
                vec![],
                outcome(Type::Prim(Prim::N), "ioerr"),
            ),
            (
                CsvRead,
                vec![s.clone()],
                outcome(Type::Seq(Box::new(strings)), "csverr"),
            ),
            (CsvRead, vec![s.clone()], outcome(table.clone(), "csverr")),
            (
                CsvWrite,
                vec![s.clone(), table.clone()],
                outcome(unit.clone(), "csverr"),
            ),
            (
                ArrowRead,
                vec![s.clone()],
                outcome(table.clone(), "dataerr"),
            ),
            (
                ParquetRead,
                vec![s.clone()],
                outcome(table.clone(), "dataerr"),
            ),
            (
                ArrowWrite,
                vec![s.clone(), table.clone()],
                outcome(unit.clone(), "dataerr"),
            ),
            (
                ParquetWrite,
                vec![s.clone(), table],
                outcome(unit.clone(), "dataerr"),
            ),
        ];
        for (operation, inputs, output) in cases {
            let refs: Vec<_> = inputs.iter().collect();
            assert!(
                NativeCallableContract::host_constructor(None, operation, &refs, &output, false),
                "{operation:?}"
            );
            let mut wrong = refs.clone();
            wrong.push(&unit);
            assert!(!NativeCallableContract::host_constructor(
                None, operation, &wrong, &output, false
            ));
            assert!(!NativeCallableContract::host_constructor(
                None,
                operation,
                &refs,
                &action(unit.clone()),
                false
            ));
            if let Type::Action(result) = &output {
                if let Type::Result(_, error) = result.as_ref() {
                    for change_name in [false, true] {
                        let mut forged = output.clone();
                        let Type::Action(result) = &mut forged else {
                            unreachable!()
                        };
                        let Type::Result(_, error) = result.as_mut() else {
                            unreachable!()
                        };
                        let Type::Nominal(owner) = error.as_mut() else {
                            unreachable!()
                        };
                        if change_name {
                            owner.name = "lookalike".into();
                        } else {
                            owner.id = 7;
                        }
                        assert!(!NativeCallableContract::host_constructor(
                            None, operation, &refs, &forged, false
                        ));
                    }
                    assert!(matches!(error.as_ref(), Type::Nominal(_)));
                }
            }
        }
        for operation in [ArrowFold, ArrowFoldUntil, ActionMap, QueryProfile, Execute] {
            assert!(!NativeCallableContract::host_constructor(
                None,
                operation,
                &[],
                &outcome(unit.clone(), "dataerr"),
                false
            ));
        }
    }
}
