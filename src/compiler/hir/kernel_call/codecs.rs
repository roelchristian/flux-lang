//! Checked input, result and schema contracts for the pure text codecs.
use super::{CoreOp, HirProgram, Prim, TableSchema, Type};

pub(in crate::compiler::hir) fn codec_signature(
    program: Option<&HirProgram>,
    operation: CoreOp,
    inputs: &[&Type],
    output: &Type,
) -> bool {
    let ([input], Type::Result(value, failure)) = (inputs, output) else {
        return false;
    };
    let owner = match operation {
        CoreOp::CsvDecode | CoreOp::CsvEncode => "csverr",
        CoreOp::JsonDecode | CoreOp::JsonEncode => "jsonerr",
        _ => return false,
    };
    if !matches!(failure.as_ref(), Type::Nominal(id)
        if id.name == owner && crate::standard_errors::owner_id(owner) == Some(id.id))
        || input.find_map(Type::variable_id).is_some()
        || value.find_map(Type::variable_id).is_some()
    {
        return false;
    }
    let text = Type::Prim(Prim::S);
    match operation {
        CoreOp::JsonEncode => **value == text,
        CoreOp::JsonDecode => {
            **input == text
                && crate::types::json_decodable(
                    value,
                    |ty| Some(ty.clone()),
                    |ty| match program?.nominal_layout(ty)?.as_ref() {
                        TableSchema::Named(fields) => Some(fields.clone()),
                        TableSchema::Positional(_) => None,
                    },
                )
        }
        CoreOp::CsvDecode => **input == text && csv_schema(program, value),
        CoreOp::CsvEncode => **value == text && csv_schema(program, input),
        _ => false,
    }
}

fn csv_schema(program: Option<&HirProgram>, table: &Type) -> bool {
    let Type::Table(row) = table else {
        return false;
    };
    let layout;
    let fields = match row.as_ref() {
        Type::Record(row) if row.tail.is_none() => &row.fields,
        _ => {
            let Some(schema) = program.and_then(|program| program.instance_schema(table)) else {
                return false;
            };
            layout = schema;
            let TableSchema::Named(fields) = layout.as_ref() else {
                return false;
            };
            fields
        }
    };
    !fields.is_empty()
        && fields.iter().all(|(_, cell)| {
            let cell = match cell {
                Type::Optional(value) => value.as_ref(),
                value => value,
            };
            matches!(
                cell,
                Type::Prim(
                    Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R | Prim::B | Prim::S | Prim::C
                )
            )
        })
}
