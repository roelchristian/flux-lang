mod commands;
mod session;
mod settings;
mod terminal;

use super::config::runtime_options;
use session::{Host, Session};
use std::{
    borrow::Cow,
    io::{self, BufRead},
};

const MAX_PENDING_BYTES: usize = 64 * 1024;

pub(super) fn repl() -> Result<u8, String> {
    let options = runtime_options()?;
    if let Some(mut terminal) = terminal::Terminal::new()? {
        println!(
            "Flux Draft {} {} (implementation {})\nType :help for commands; :quit or Ctrl-D to exit.",
            flux_lang::LANGUAGE_DRAFT,
            flux_lang::LANGUAGE_RELEASE,
            env!("CARGO_PKG_VERSION")
        );
        let mut session = Session::new(options, true);
        let mut docs = DocPrefix::default();
        loop {
            match terminal.read(&session.completions())? {
                terminal::Read::Eof => break,
                terminal::Read::Cancelled => docs.clear(),
                terminal::Read::Submission(source) => {
                    if source.len() > MAX_PENDING_BYTES {
                        docs.clear();
                        eprintln!("REPL submission exceeds 64 KiB");
                        continue;
                    }
                    match docs.submission(&source) {
                        Ok(Some(submission)) => {
                            terminal.remember(&source)?;
                            if !submit(&mut session, &submission) {
                                break;
                            }
                        }
                        Ok(None) => {}
                        Err(error) => eprintln!("{error}"),
                    }
                }
            }
        }
    } else {
        plain(&mut Session::new(options, false))?;
    }
    Ok(0)
}

fn blank(line: &str) -> bool {
    flux_lang::lexer::lex(line).is_ok_and(|tokens| tokens.is_empty())
}

#[derive(Default)]
struct DocPrefix {
    lines: String,
}

impl DocPrefix {
    fn clear(&mut self) {
        self.lines.clear();
    }

    fn submission<'a>(&mut self, source: &'a str) -> Result<Option<Cow<'a, str>>, &'static str> {
        if blank(source) {
            if source.is_empty() {
                self.clear();
            }
            let documentation = flux_lang::documentation_comments(source).unwrap_or_default();
            let mut documentation = documentation.iter().peekable();
            for (index, line) in source.lines().enumerate() {
                if documentation
                    .peek()
                    .is_some_and(|doc| doc.line == index + 1)
                {
                    documentation.next();
                    if line.len() + self.lines.len() + 1 > MAX_PENDING_BYTES {
                        self.clear();
                        return Err("REPL submission exceeds 64 KiB");
                    }
                    self.lines.push_str(line);
                    self.lines.push('\n');
                } else {
                    self.clear();
                }
            }
            return Ok(None);
        }
        let mut docs = std::mem::take(&mut self.lines);
        if docs.is_empty()
            || !flux_lang::lexer::lex(source).is_ok_and(|tokens| session::declaration(&tokens))
        {
            return Ok(Some(Cow::Borrowed(source)));
        }
        if docs.len() + source.len() > MAX_PENDING_BYTES {
            return Err("REPL submission exceeds 64 KiB");
        }
        docs.push_str(source);
        Ok(Some(Cow::Owned(docs)))
    }
}

fn submit(session: &mut Session, source: &str) -> bool {
    let mut host = Host {
        input: &mut flux_lang::FsInput,
        stdin: &mut io::stdin().lock(),
        output: &mut io::stdout(),
    };
    match session.dispatch(source.trim_end(), &mut host) {
        Ok(proceed) => proceed,
        Err(error) => {
            // Do not allow an input line or a path to inject terminal controls
            // into diagnostics. User program output still follows Flux I/O.
            for line in error.split('\n') {
                eprintln!("{}", session::visible(line));
            }
            true
        }
    }
}

enum ReadLine {
    End,
    TooLong,
    Line,
}

// Drain an oversized line without accumulating it. Do not consume past its
// newline: an explicitly executed Flux action may consume following input.
fn read_line(input: &mut dyn BufRead, line: &mut Vec<u8>, budget: usize) -> io::Result<ReadLine> {
    line.clear();
    let mut over = false;
    loop {
        let buffer = input.fill_buf()?;
        if buffer.is_empty() {
            return Ok(if over {
                ReadLine::TooLong
            } else if line.is_empty() {
                ReadLine::End
            } else {
                ReadLine::Line
            });
        }
        let newline = buffer.iter().position(|&byte| byte == b'\n');
        let n = newline.map_or(buffer.len(), |i| i + 1);
        if !over {
            if n > budget - line.len() {
                line.clear();
                over = true;
            } else {
                line.extend_from_slice(&buffer[..n]);
            }
        }
        input.consume(n);
        if newline.is_some() {
            return Ok(if over {
                ReadLine::TooLong
            } else {
                ReadLine::Line
            });
        }
    }
}

fn submit_pending(session: &mut Session, docs: &mut DocPrefix, pending: &str) -> bool {
    match docs.submission(pending) {
        Ok(Some(source)) => submit(session, &source),
        Ok(None) => true,
        Err(error) => {
            eprintln!("{error}");
            true
        }
    }
}

fn plain(session: &mut Session) -> Result<(), String> {
    let stdin = io::stdin();
    let mut line = Vec::new();
    let mut pending = String::new();
    let mut docs = DocPrefix::default();
    loop {
        // Dispatch (including at EOF) may read from the same stdin. Drop
        // the reader lock at the end of this statement, before any dispatch.
        let state = read_line(
            &mut stdin.lock(),
            &mut line,
            MAX_PENDING_BYTES - pending.len(),
        )
        .map_err(|e| e.to_string())?;
        match state {
            ReadLine::End => {
                if !pending.is_empty() {
                    // At EOF a complete layout body can be committed as if
                    // the final physical line were blank. An unmatched
                    // explicit delimiter or a missing body is still incomplete.
                    if !pending.ends_with('\n') {
                        pending.push('\n');
                    }
                    if commands::needs_more(&pending) {
                        eprintln!("incomplete REPL submission at end of input");
                    } else {
                        submit_pending(session, &mut docs, &pending);
                    }
                }
                break;
            }
            ReadLine::TooLong => {
                pending.clear();
                docs.clear();
                eprintln!("REPL submission exceeds 64 KiB");
                continue;
            }
            ReadLine::Line => {}
        }
        let line = std::str::from_utf8(&line).map_err(|_| "REPL input must be UTF-8")?;
        pending.push_str(line);
        // Editor validation receives an unterminated last line. Do the same
        // for piped input so a line ending by itself is not a layout commit.
        let submission = pending.strip_suffix('\n').unwrap_or(&pending);
        let submission = submission.strip_suffix('\r').unwrap_or(submission);
        if commands::needs_more(submission) {
            continue;
        }
        let proceed = submit_pending(session, &mut docs, &pending);
        pending.clear();
        if !proceed {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_oversized_line_is_drained_but_the_next_line_is_not_consumed() {
        let mut input = io::BufReader::with_capacity(3, &b"large-input\n123\n"[..]);
        let mut line = Vec::new();
        assert!(matches!(
            read_line(&mut input, &mut line, 4).unwrap(),
            ReadLine::TooLong
        ));
        assert!(line.is_empty());
        assert!(matches!(
            read_line(&mut input, &mut line, 4).unwrap(),
            ReadLine::Line
        ));
        assert_eq!(line, b"123\n");
        assert!(matches!(
            read_line(&mut input, &mut line, 4).unwrap(),
            ReadLine::End
        ));
    }

    #[test]
    fn standalone_docs_attach_only_to_the_next_contiguous_declaration() {
        let mut docs = DocPrefix::default();
        assert!(docs.submission("--- First.\n").unwrap().is_none());
        assert!(docs.submission("--- Second.\n").unwrap().is_none());
        assert_eq!(
            docs.submission("x := 9z\n").unwrap().unwrap(),
            "--- First.\n--- Second.\nx := 9z\n"
        );
        for separation in [
            "\n",
            "-- regular\n",
            "{- regular -}\n",
            "{-\n--- hidden docs\n-}\n",
            ":scope\n",
            "1\n",
            "---- not docs\n",
        ] {
            docs.submission("--- Isolated.\n").unwrap();
            docs.submission(separation).unwrap();
            assert_eq!(docs.submission("y := 1z\n").unwrap().unwrap(), "y := 1z\n");
        }
        let long = format!("---{}\n", "a".repeat(MAX_PENDING_BYTES - 5));
        assert!(docs.submission(&long).unwrap().is_none());
        assert!(docs.submission("y := 1z\n").is_err());
        assert_eq!(docs.submission("y := 1z\n").unwrap().unwrap(), "y := 1z\n");
    }
}
