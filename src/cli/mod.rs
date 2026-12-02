mod commands;
mod config;
mod repl;

use flux_lang::parser::MemberKind;
use std::process::ExitCode;

pub(crate) fn main() -> ExitCode {
    match commands::cli() {
        Ok(status) => ExitCode::from(status),
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

fn member_label(kind: &MemberKind) -> String {
    match kind {
        MemberKind::Callable(arity) => format!("callable/{arity}"),
        MemberKind::Constructor(arity) => format!("constructor/{arity}"),
        MemberKind::Value => "value".into(),
        MemberKind::Record => "record".into(),
        MemberKind::Sum => "sum".into(),
    }
}

fn action_effect_suffix(effects: Option<&[String]>, parameters: &[(usize, String)]) -> String {
    let Some(effects) = effects else {
        return String::new();
    };
    let effects = effects.join(", ");
    let mut suffix = format!(" [action effects: {{{effects}}}]");
    if !parameters.is_empty() {
        let bindings = parameters
            .iter()
            .map(|(index, name)| format!("{index}: ~{name}"))
            .collect::<Vec<_>>()
            .join(", ");
        suffix.push_str(&format!(" [action effect parameters: {{{bindings}}}]"));
    }
    suffix
}
