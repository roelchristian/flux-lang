//! One catalogue supplies dispatch, help and terminal completion.
use super::session::{Expression, Host, Session};
use flux_lang::parser::needs_continuation;
use std::io::Write;

#[derive(Clone, Copy)]
enum Command {
    Help,
    Type,
    Schema,
    Sig,
    Doc,
    Scope,
    Modules,
    Load,
    View,
    Time,
    History,
    Replay,
    Set,
    Reset,
    Quit,
}

#[derive(Clone, Copy)]
enum Arguments {
    None,
    Optional,
    Raw,
    Expression,
}

struct Spec {
    command: Command,
    name: &'static str,
    usage: &'static str,
    help: &'static str,
    args: Arguments,
}

macro_rules! commands {
    ($(($command:ident, $name:literal, $usage:literal, $help:literal, $args:ident)),* $(,)?) => {
        &[$(Spec {
            command: Command::$command, name: $name, usage: $usage,
            help: $help, args: Arguments::$args
        }),*]
    };
}

const COMMANDS: &[Spec] = commands!(
    (
        Type,
        ":type",
        "EXPR",
        "show the static type without evaluating",
        Expression
    ),
    (
        Schema,
        ":schema",
        "EXPR",
        "show a table's static schema without evaluating",
        Expression
    ),
    (
        Sig,
        ":sig",
        "NAME",
        "show a checked signature or callable arity",
        Raw
    ),
    (
        Doc,
        ":doc",
        "NAME",
        "show declaration documentation or builtin help",
        Raw
    ),
    (
        Scope,
        ":scope",
        "",
        "list visible names and signatures",
        None
    ),
    (Modules, ":modules", "", "list loaded module aliases", None),
    (
        Load,
        ":load",
        "PATH",
        "load and check a file of declarations without executing it",
        Raw
    ),
    (
        View,
        ":view",
        "EXPR",
        "evaluate with the selected display settings",
        Expression
    ),
    (
        Time,
        ":time",
        "EXPR",
        "evaluate and report elapsed time",
        Expression
    ),
    (
        History,
        ":history",
        "",
        "list successful expressions from this session",
        None
    ),
    (
        Replay,
        ":replay",
        "N",
        "evaluate expression N again (including its explicit effects)",
        Raw
    ),
    (
        Set,
        ":set",
        "[KEY VALUE]",
        "show or set rows, cols, ascii, precision, and display",
        Optional
    ),
    (
        Reset,
        ":reset",
        "",
        "restore the initial scope; completed effects are not undone",
        None
    ),
    (
        Help,
        ":help",
        "[NAME]",
        "show commands or documentation for a name",
        Optional
    ),
    (
        Quit,
        ":quit",
        "",
        "leave the REPL (:q also works alone)",
        None
    ),
);

fn parts(line: &str) -> (&str, &str) {
    let line = line.trim_start();
    let (head, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    (head, args.trim_start())
}

fn classify(line: &str) -> Option<(&'static Spec, &str)> {
    let (head, args) = parts(line);
    let args = args.trim_end();
    let name = if head == ":q" { ":quit" } else { head };
    // Do not steal the Flux conversion ':q VALUE'.
    if name == ":quit" && !args.is_empty() {
        return None;
    }
    COMMANDS
        .iter()
        .find(|spec| spec.name == name)
        .map(|spec| (spec, args))
}

/// The terminal uses the same command boundary and argument classification
/// as dispatch. Paths and settings remain opaque; expression arguments use
/// the ordinary Flux highlighter. In particular, `:q VALUE` is a conversion.
pub(super) fn highlight_parts(source: &str) -> Option<(std::ops::Range<usize>, Option<usize>)> {
    let (spec, _) = classify(source)?;
    let trimmed = source.trim_start();
    let start = source.len() - trimmed.len();
    let head_end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    let expression = matches!(spec.args, Arguments::Expression).then_some(start + head_end);
    Some((start..start + head_end, expression))
}

pub(super) fn needs_more(source: &str) -> bool {
    match classify(source) {
        Some((spec, _)) => {
            // A trailing blank line is a layout commit, not expression text
            // to discard before testing whether the submission is complete.
            matches!(spec.args, Arguments::Expression) && needs_continuation(parts(source).1)
        }
        None => needs_continuation(source),
    }
}

pub(super) fn names() -> impl Iterator<Item = &'static str> {
    COMMANDS.iter().map(|spec| spec.name).chain([":q"])
}

fn usage(spec: &Spec) -> String {
    if spec.usage.is_empty() {
        spec.name.to_owned()
    } else {
        format!("{} {}", spec.name, spec.usage)
    }
}

fn help(out: &mut dyn Write, name: &str, session: &mut Session) -> Result<(), String> {
    if !name.is_empty() {
        if let Some((spec, "")) = classify(name) {
            return writeln!(out, "{}  {}", usage(spec), spec.help).map_err(|e| e.to_string());
        }
        return session.documentation(name, out);
    }
    writeln!(out, "Use one line, continue an open delimiter, or indent a layout body and finish it with a blank line. Expressions print their value and type.").map_err(|e| e.to_string())?;
    for spec in COMMANDS {
        writeln!(out, "{:<15} {}", usage(spec), spec.help).map_err(|e| e.to_string())?;
    }
    writeln!(
        out,
        "Parenthesize a suspended action to inspect it; use ! to execute it."
    )
    .map_err(|e| e.to_string())
}

impl Session {
    pub(super) fn dispatch(&mut self, line: &str, host: &mut Host<'_>) -> Result<bool, String> {
        let Some((spec, args)) = classify(line) else {
            self.submission(line, host)?;
            return Ok(true);
        };
        if matches!(spec.args, Arguments::None) && !args.is_empty()
            || matches!(spec.args, Arguments::Raw | Arguments::Expression) && args.is_empty()
        {
            return Err(format!("usage: {}", usage(spec)));
        }
        match spec.command {
            Command::Quit => return Ok(false),
            Command::Help => help(host.output, args, self)?,
            Command::Type => self.expression(args, Expression::Type, host)?,
            Command::Schema => self.expression(args, Expression::Schema, host)?,
            Command::Sig => self.signature(args, host.output)?,
            Command::Doc => self.documentation(args, host.output)?,
            Command::Scope => self.scope(host.output)?,
            Command::Modules => self.modules(host.output)?,
            Command::Load => self.load(args, host.output)?,
            Command::View => self.expression(args, Expression::Present, host)?,
            Command::Time => self.expression(args, Expression::Time, host)?,
            Command::History => self.history(host.output)?,
            Command::Replay => self.replay(args, host)?,
            Command::Set => self.settings.apply(args, host.output)?,
            Command::Reset => {
                self.reset();
                writeln!(host.output, "session reset").map_err(|e| e.to_string())?;
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_unique_and_q_is_contextual() {
        let mut seen = std::collections::HashSet::new();
        assert!(names().all(|name| seen.insert(name)));
        assert!(matches!(
            classify(":q"),
            Some((
                Spec {
                    command: Command::Quit,
                    ..
                },
                ""
            ))
        ));
        assert!(classify(":q 5").is_none());
    }

    #[test]
    fn continuation_is_only_for_flux_syntax() {
        assert!(!needs_more(":load \"[a\""));
        assert!(!needs_more(":doc ["));
        assert!(needs_more(":type #["));
        assert!(needs_more(":view |> =>"));
        assert!(needs_more("{- open comment"));
        assert!(needs_more(":type + 1 {- outer {- nested -}"));
        assert!(!needs_more(":type + 1 {- closed -} 2"));
        assert!(!needs_more(":doc {-"));
    }

    #[test]
    fn layout_continues_until_a_blank_line_without_changing_delimiter_rules() {
        assert!(needs_more("copy(x:z):z :="));
        assert!(needs_more("copy(x:z):z :=\n    x"));
        assert!(!needs_more("copy(x:z):z :=\n    x\n    "));
        assert!(needs_more(":type !^ =>\n    ! print \"later\""));
        assert!(!needs_more(":type !^ =>\n    ! print \"later\"\n"));
        assert!(needs_more(":type !^ =>\n"));
        assert!(needs_more(":type [\n    1\n"));
        assert!(!needs_more(":doc =>"));
    }
}
