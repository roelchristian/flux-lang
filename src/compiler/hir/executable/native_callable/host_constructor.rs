//! A saturated host constructor stores checked operands; it never performs
//! I/O. The separate VM force adapter owns grants and actual host execution.
use super::*;
use crate::HostCapability;

impl NativeCallableContract {
    pub(crate) fn host_constructor(
        operation: CoreOp,
        inputs: &[&Type],
        output: &Type,
        template: bool,
    ) -> bool {
        let Some(spec) = crate::builtins::for_operation(operation) else {
            return false;
        };
        let Some(effect) = operation
            .native_host_effect()
            .filter(|effect| effect.complete)
        else {
            return false;
        };
        let contract = spec.execution_contract(inputs, output, None);
        if spec.availability != Availability::Runtime
            || spec.arity != inputs.len()
            || contract.effect != Effect::ConstructAction
            || contract.callbacks != CallbackBehavior::NoCallbacks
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
                    && (csv_table(success)
                        || matches!(success.as_ref(), Type::Seq(row) if sequence_text(row)))
            }
            CsvWrite => {
                inputs.len() == 2
                    && text(&inputs[0])
                    && csv_table(inputs[1])
                    && effect.guard == HostCapability::FileWrite
                    && standard("csverr")
                    && primitive(success, Prim::Unit)
            }
            ArrowRead | ParquetRead => {
                inputs.len() == 1
                    && text(&inputs[0])
                    && effect.guard == HostCapability::FileRead
                    && standard("dataerr")
                    && binary_table(success)
            }
            ArrowWrite | ParquetWrite => {
                inputs.len() == 2
                    && text(&inputs[0])
                    && binary_table(inputs[1])
                    && effect.guard == HostCapability::FileWrite
                    && standard("dataerr")
                    && primitive(success, Prim::Unit)
            }
            _ => false,
        }
    }
}

fn binary_table(ty: &Type) -> bool {
    matches!(ty, Type::Table(row)
        if matches!(row.as_ref(), Type::Record(row) if row.tail.is_none() && !row.fields.is_empty()))
}

fn csv_table(ty: &Type) -> bool {
    let Type::Table(row) = ty else {
        return false;
    };
    let Type::Record(row) = row.as_ref() else {
        return false;
    };
    row.tail.is_none()
        && !row.fields.is_empty()
        && row.fields.iter().all(|(_, ty)| {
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
                NativeCallableContract::host_constructor(operation, &refs, &output, false),
                "{operation:?}"
            );
            let mut wrong = refs.clone();
            wrong.push(&unit);
            assert!(!NativeCallableContract::host_constructor(
                operation, &wrong, &output, false
            ));
            assert!(!NativeCallableContract::host_constructor(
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
                            operation, &refs, &forged, false
                        ));
                    }
                    assert!(matches!(error.as_ref(), Type::Nominal(_)));
                }
            }
        }
        for operation in [ArrowFold, ArrowFoldUntil, ActionMap, QueryProfile, Execute] {
            assert!(!NativeCallableContract::host_constructor(
                operation,
                &[],
                &outcome(unit.clone(), "dataerr"),
                false
            ));
        }
    }
}
