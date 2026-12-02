//! Terminal-only editing. The REPL's plain reader owns non-TTY input and
//! Flux program effects read ordinary cooked stdin between editor sessions.
use super::commands::needs_more;
mod highlight;

use flux_lang::lexer;
use rustyline::{
    completion::{Completer, Pair},
    error::ReadlineError,
    highlight::{CmdKind, Highlighter},
    hint::Hinter,
    history::MemHistory,
    validate::{ValidationContext, ValidationResult, Validator},
    Cmd, CompletionType, ConditionalEventHandler, Config, Context, Editor, Event, EventContext,
    EventHandler, Helper, KeyCode, KeyEvent, Modifiers, RepeatCount,
};
use std::{
    borrow::Cow,
    io::{self, IsTerminal},
};

const INDENT: usize = 4;
const HISTORY_ENTRIES: usize = 128;

pub(super) enum Read {
    Submission(String),
    Cancelled,
    Eof,
}

pub(super) struct Terminal {
    editor: Editor<FluxHelper, MemHistory>,
}

impl Terminal {
    pub(super) fn new() -> Result<Option<Self>, String> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Ok(None);
        }
        let config = Config::builder()
            .max_history_size(HISTORY_ENTRIES)
            .map_err(|error| error.to_string())?
            .auto_add_history(false)
            .completion_type(CompletionType::List)
            .build();
        let editor = Editor::with_config(config).map_err(|error| error.to_string())?;
        let mut terminal = Self { editor };
        terminal.editor.set_helper(Some(FluxHelper {
            candidates: Vec::new(),
            colour: highlight::colour_enabled(),
        }));
        terminal.bind(KeyEvent(KeyCode::Enter, Modifiers::NONE), EditingKey::Enter);
        terminal.bind(KeyEvent::ctrl('J'), EditingKey::Enter);
        terminal.bind(KeyEvent(KeyCode::Tab, Modifiers::NONE), EditingKey::Tab);
        Ok(Some(terminal))
    }

    fn bind(&mut self, key: KeyEvent, handler: EditingKey) {
        self.editor
            .bind_sequence(key, EventHandler::Conditional(Box::new(handler)));
    }

    pub(super) fn read(&mut self, candidates: &[String]) -> Result<Read, String> {
        let helper = self.editor.helper_mut().expect("terminal helper installed");
        helper.candidates.clear();
        helper.candidates.extend_from_slice(candidates);
        helper.candidates.sort_unstable();
        helper.candidates.dedup();
        match self.editor.readline("flux> ") {
            Ok(line) => Ok(Read::Submission(line)),
            Err(ReadlineError::Interrupted) => Ok(Read::Cancelled),
            Err(ReadlineError::Eof) => Ok(Read::Eof),
            Err(error) => Err(error.to_string()),
        }
    }

    pub(super) fn remember(&mut self, line: &str) -> Result<(), String> {
        self.editor
            .add_history_entry(line)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

#[derive(Default)]
struct FluxHelper {
    candidates: Vec<String>,
    colour: bool,
}

impl Completer for FluxHelper {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        position: usize,
        _context: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let Some((start, prefix)) = completion_prefix(line, position) else {
            return Ok((position, Vec::new()));
        };
        let matches = self
            .candidates
            .iter()
            .filter(|candidate| {
                candidate.starts_with(prefix)
                    && candidate.bytes().all(|b| b.is_ascii_graphic())
                    && (!candidate.starts_with(':') || line[..start].trim().is_empty())
            })
            .take(256)
            .map(|candidate| Pair {
                display: candidate.clone(),
                replacement: candidate.clone(),
            })
            .collect();
        Ok((start, matches))
    }
}

impl Hinter for FluxHelper {
    type Hint = String;
}
impl Highlighter for FluxHelper {
    fn highlight<'l>(&self, line: &'l str, _position: usize) -> Cow<'l, str> {
        if self.colour {
            highlight::source(line)
        } else {
            Cow::Borrowed(line)
        }
    }

    fn highlight_char(&self, _line: &str, _position: usize, _kind: CmdKind) -> bool {
        // Redraw deletions and token boundaries as well as inserted text, so
        // removing a quote or finishing a comment cannot leave stale colours.
        self.colour
    }
}
impl Helper for FluxHelper {}
impl Validator for FluxHelper {
    fn validate(&self, context: &mut ValidationContext<'_>) -> rustyline::Result<ValidationResult> {
        Ok(if needs_more(context.input()) {
            ValidationResult::Incomplete
        } else {
            ValidationResult::Valid(None)
        })
    }
}

fn completion_prefix(line: &str, position: usize) -> Option<(usize, &str)> {
    let before = line.get(..position)?;
    let tokens = lexer::lex_canonical(before).ok()?;
    // The lexer omits comments. If the remaining bytes after the last token
    // include a comment opener on this line, Tab must not complete inside it.
    let tail = &before[tokens.last().map_or(0, |token| token.end)..];
    if tail.rsplit('\n').next()?.contains("--") {
        return None;
    }
    let start = before
        .char_indices()
        .rev()
        .find(|&(_, ch)| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | ':')))
        .map_or(0, |(at, ch)| at + ch.len_utf8());
    let prefix = &before[start..];
    (!prefix.is_empty()).then_some((start, prefix))
}

enum EditingKey {
    Enter,
    Tab,
}

impl ConditionalEventHandler for EditingKey {
    fn handle(
        &self,
        _event: &Event,
        _repeat: RepeatCount,
        _positive: bool,
        context: &EventContext<'_>,
    ) -> Option<Cmd> {
        let before = context.line().get(..context.pos())?;
        match self {
            Self::Enter if needs_more(context.line()) => Some(Cmd::Insert(
                1,
                format!("\n{}", " ".repeat(next_indent(before))),
            )),
            Self::Tab => {
                let gutter = before.rsplit('\n').next()?;
                if gutter.bytes().all(|byte| matches!(byte, b' ' | b'\t')) {
                    let spaces = INDENT - margin(gutter) % INDENT;
                    Some(Cmd::Insert(1, " ".repeat(spaces)))
                } else {
                    None
                }
            }
            Self::Enter => None,
        }
    }
}

fn margin(line: &str) -> usize {
    line.bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .fold(0, |width, byte| {
            if byte == b'\t' {
                width + INDENT - width % INDENT
            } else {
                width + 1
            }
        })
}

fn next_indent(before: &str) -> usize {
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    let fallback = margin(&before[line_start..]);
    let Ok(tokens) = lexer::lex_canonical(before) else {
        return fallback;
    };
    if tokens.last().is_some_and(|token| {
        token.start >= line_start && matches!(token.text.as_str(), "=>" | ":=" | "::")
    }) {
        return fallback + INDENT;
    }
    let mut stack = Vec::new();
    for token in tokens {
        // Tokens ending in an opening delimiter are compound openers or the
        // delimiter itself; string/character tokens end in a quote instead.
        match token.text.as_bytes().last() {
            Some(b'{' | b'[' | b'(') => stack.push(token.start),
            _ if matches!(token.text.as_str(), "}" | "]" | ")") => {
                stack.pop();
            }
            _ => {}
        }
    }
    let Some(opening) = stack.pop() else {
        return fallback;
    };
    let start = before[..opening].rfind('\n').map_or(0, |at| at + 1);
    margin(&before[start..]) + INDENT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_keeps_command_and_qualified_prefixes_but_not_literals() {
        assert_eq!(completion_prefix(":ty", 3), Some((0, ":ty")));
        assert_eq!(
            completion_prefix("@: &math.si []", 11),
            Some((4, "math.si"))
        );
        assert_eq!(completion_prefix("2 -- ma", 7), None);
        assert_eq!(completion_prefix("\"math.si", 8), None);
        for source in ["{- math.si", "{- outer\n{- nested -}\nmath.si"] {
            assert_eq!(completion_prefix(source, source.len()), None);
        }
        let source = "{- -- closed -} math.si";
        assert_eq!(
            completion_prefix(source, source.len()),
            Some((16, "math.si"))
        );
    }

    #[test]
    fn indentation_uses_the_innermost_lexical_opener() {
        assert_eq!(next_indent("!^{"), 4);
        assert_eq!(next_indent("!^{\n    x := #[ -- [ }"), 8);
        assert_eq!(next_indent("!^{\n    x := #[\n        2\n    ];"), 4);
        assert_eq!(next_indent("!^{\n    \"[{(\";"), 4);
        assert_eq!(next_indent("!^ =>"), 4);
        assert_eq!(next_indent("!^ =>\n    x := -- next line"), 8);
        assert_eq!(next_indent(":load file"), 0);
    }
}
