mod commands;
mod config;
mod repl;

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
