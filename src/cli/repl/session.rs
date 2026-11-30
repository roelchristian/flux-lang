//! Committed declarations and static metadata are separate from expression execution.
use super::{super::action_effect_suffix, settings::Settings};
use flux_lang::{
    check::Inspection,
    lexer,
    modules::{self, ImportTarget, LoadedImport, LoadedProgram, SourceMap},
    parser::{MemberKind, SyntaxPolicy},
    semantic::{
        inspect_session, prepare_modules_timed, InspectionBinding, Mode, Policy, SessionInspection,
        Timings,
    },
    Error, RuntimeInput, RuntimeOptions,
};
use std::{
    borrow::Cow,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const PRELUDE: &str = "<< \"io\" : io\n";
const ROOT: &str = "<repl>";

pub(super) struct Host<'a> {
    pub(super) input: &'a mut dyn RuntimeInput,
    pub(super) stdin: &'a mut dyn BufRead,
    pub(super) output: &'a mut dyn Write,
}

pub(super) struct Session {
    declarations: Vec<(PathBuf, String)>,
    expressions: Vec<String>,
    checked: Option<SessionInspection>,
    inspected: Option<InspectedExpression>,
    options: RuntimeOptions,
    interactive: bool,
    pub(super) syntax: SyntaxPolicy,
    pub(super) settings: Settings,
}

#[derive(Clone, Copy)]
pub(super) enum Expression {
    Type,
    Schema,
    View,
    Present,
    Time,
}

/// A one-entry, static-only cache. Loading again is mandatory: a source
/// dependency can change even if the committed fragments and query match.
struct InspectedExpression {
    value: Inspection,
    action_effects: Option<Vec<String>>,
    action_effect_parameters: Vec<(usize, String)>,
    root: PathBuf,
    sources: SourceMap,
    imports: Vec<LoadedImport>,
}

impl InspectedExpression {
    fn new(
        loaded: &LoadedProgram,
        value: Inspection,
        action_effects: Option<Vec<String>>,
        action_effect_parameters: Vec<(usize, String)>,
    ) -> Self {
        Self {
            value,
            action_effects,
            action_effect_parameters,
            root: loaded.root.clone(),
            sources: loaded.sources.clone(),
            imports: loaded.imports().to_vec(),
        }
    }

    fn matches(&self, loaded: &LoadedProgram) -> bool {
        let old = self.sources.files();
        let new = loaded.sources.files();
        self.root == loaded.root
            && self.imports == loaded.imports()
            && old.len() == new.len()
            && old
                .iter()
                .zip(new)
                .all(|(a, b)| a.path == b.path && a.base == b.base && a.text == b.text)
    }
}

// Keep the user text and offset mapping independent of the compiler's
// synthetic wrapper or automatically inserted declaration terminator.
struct Snippet<'a> {
    original: &'a str,
    offset: usize,
    prefix: usize,
    wrapped_len: usize,
    indent: usize,
}

/// Preserve LF, CRLF and bare CR while adding the canonical wrapper's
/// indentation. Match the lexer/layout definition of a physical source line.
fn source_lines(mut source: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if source.is_empty() {
            return None;
        }
        let end = source
            .bytes()
            .position(|byte| matches!(byte, b'\r' | b'\n'))
            .map_or(source.len(), |i| {
                i + if source.as_bytes().get(i..i + 2) == Some(b"\r\n") {
                    2
                } else {
                    1
                }
            });
        let (line, rest) = source.split_at(end);
        source = rest;
        Some(line)
    })
}

impl Snippet<'_> {
    fn authored_position(&self, local: usize) -> usize {
        let mut at = local.saturating_sub(self.prefix);
        if self.indent == 0 {
            return at.min(self.original.len());
        }
        let mut authored = 0;
        for line in source_lines(self.original) {
            at = at.saturating_sub(self.indent);
            if at <= line.len() {
                return authored + at;
            }
            at -= line.len();
            authored += line.len();
        }
        authored
    }

    fn diagnostic(&self, source: &SourceMap, error: &Error, interactive: bool) -> String {
        let locate = |global: usize| {
            let local = global.checked_sub(self.offset);
            if let Some(local) = local.filter(|local| *local <= self.wrapped_len) {
                let position = self.authored_position(local);
                return Some((ROOT, self.original, position));
            }
            source.locate(global)
        };
        if interactive {
            error.diagnostic_interactive_with(locate)
        } else {
            error.diagnostic_with(locate)
        }
    }
}

pub(super) fn visible(text: &str) -> String {
    render_visible(text, false)
}

fn visible_lines(text: &str) -> String {
    render_visible(text, true)
}

fn render_visible(text: &str, preserve_lines: bool) -> String {
    let mut rendered = String::new();
    for c in text.chars() {
        if c == '\n' && preserve_lines {
            rendered.push(c);
        } else if c.is_control()
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            rendered.extend(c.escape_default());
        } else {
            rendered.push(c);
        }
    }
    rendered
}

impl Session {
    #[cfg(test)]
    pub(super) fn historical(options: RuntimeOptions, interactive: bool) -> Self {
        Self::with_syntax(options, interactive, SyntaxPolicy::Historical)
    }

    pub(super) fn with_syntax(
        options: RuntimeOptions,
        interactive: bool,
        syntax: SyntaxPolicy,
    ) -> Self {
        Self {
            declarations: vec![(PathBuf::from(ROOT), PRELUDE.into())],
            expressions: Vec::new(),
            checked: None,
            inspected: None,
            options,
            interactive,
            syntax,
            settings: Settings::default(),
        }
    }

    pub(super) fn reset(&mut self) {
        self.declarations.truncate(1);
        self.checked = None;
        self.inspected = None;
    }

    fn candidate(&self, origin: &Path, text: &str) -> Result<LoadedProgram, modules::LoadError> {
        let mut fragments = self.declarations.clone();
        fragments.push((origin.to_owned(), text.to_owned()));
        modules::load_repl_parts_with_syntax(ROOT, &fragments, self.syntax)
    }

    fn load_error(&self, error: &modules::LoadError, snippet: Option<&Snippet<'_>>) -> String {
        if error.sources.locate(error.error.start).is_some() {
            if let Some(snippet) = snippet {
                return snippet.diagnostic(&error.sources, &error.error, self.interactive);
            }
            if self.interactive {
                return error.sources.diagnostic_interactive(&error.error);
            }
        }
        visible(&error.diagnostic())
    }

    fn snippet<'a>(
        &self,
        original: &'a str,
        prefix: usize,
        wrapped_len: usize,
        indent: usize,
    ) -> Snippet<'a> {
        let offset = self
            .declarations
            .iter()
            .map(|(_, text)| text.len() + 1)
            .sum();
        Snippet {
            original,
            offset,
            prefix,
            wrapped_len,
            indent,
        }
    }

    fn diagnostic(
        &self,
        loaded: &LoadedProgram,
        error: &Error,
        snippet: Option<&Snippet<'_>>,
    ) -> String {
        match snippet {
            Some(s) => s.diagnostic(&loaded.sources, error, self.interactive),
            None if self.interactive => loaded.sources.diagnostic_interactive(error),
            None => loaded.diagnostic(error),
        }
    }

    fn accept(
        &mut self,
        loaded: &LoadedProgram,
        origin: PathBuf,
        text: String,
        snippet: Option<&Snippet<'_>>,
    ) -> Result<(), String> {
        // Check the entire candidate without executing any initializer. Only
        // success changes declarations or the cached compiler metadata.
        let checked = inspect_session(loaded).map_err(|e| self.diagnostic(loaded, &e, snippet))?;
        self.declarations.push((origin, text));
        self.checked = Some(checked);
        self.inspected = None;
        Ok(())
    }

    pub(super) fn load(&mut self, path: &str, out: &mut dyn Write) -> Result<(), String> {
        let path = path
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(path);
        if path.is_empty() {
            return Err("usage: :load PATH".into());
        }
        let (origin, file) =
            modules::read_fragment(path).map_err(|error| self.load_error(&error, None))?;
        let loaded = self
            .candidate(&origin, &file)
            .map_err(|error| self.load_error(&error, None))?;
        if loaded.program.entry.is_some() {
            return Err(format!(
                "{}: :load accepts declarations only; run script entries with flux FILE",
                visible(path),
            ));
        }
        self.accept(&loaded, origin, file, None)?;
        writeln!(out, "loaded {}", visible(path)).map_err(|e| e.to_string())
    }

    fn lex_diagnostic(&self, error: Error, line: &str) -> String {
        if self.interactive {
            error.diagnostic_interactive(ROOT, line)
        } else {
            error.diagnostic(ROOT, line)
        }
    }

    pub(super) fn expression(
        &mut self,
        original: &str,
        mode: Expression,
        host: &mut Host<'_>,
    ) -> Result<(), String> {
        let started = Instant::now();
        let tokens = self
            .syntax
            .lex(original)
            .map_err(|e| self.lex_diagnostic(e, original))?;
        let Some(last) = tokens.last() else {
            return Err("expected an expression".into());
        };
        if last.text == ";" && tokens.len() == 1 {
            return Err("expected an expression".into());
        }
        let expression = if last.text == ";"
            && !flux_lang::parser::needs_continuation_with_syntax(original.trim_end(), self.syntax)
        {
            format!("{} {}", &original[..last.start], &original[last.end..])
        } else {
            original.to_owned()
        };
        // Keep a comment from consuming the synthetic closing delimiter.
        let (source, prefix, indent) = if self.syntax == SyntaxPolicy::Canonical {
            const OPEN: &str = "! =>\n";
            let mut wrapped = String::from(OPEN);
            for line in source_lines(&expression) {
                wrapped.push_str("    ");
                wrapped.push_str(line);
            }
            wrapped.push('\n');
            (wrapped, OPEN.len(), 4)
        } else {
            const OPEN: &str = "!{\n";
            (format!("{OPEN}{expression}\n}};"), OPEN.len(), 0)
        };
        let snippet = self.snippet(original, prefix, source.len(), indent);
        let root = Path::new(ROOT);
        let loaded = self
            .candidate(root, &source)
            .map_err(|e| self.load_error(&e, Some(&snippet)))?;
        if matches!(mode, Expression::Type | Expression::Schema) {
            if let Some(cached) = self
                .inspected
                .as_ref()
                .filter(|cached| cached.matches(&loaded))
            {
                return show_inspection(host.output, mode, cached);
            }
        }
        let load_time = started.elapsed();
        let diag = |error| self.diagnostic(&loaded, &error, Some(&snippet));
        let mut timings = Timings::default();
        let prepared = prepare_modules_timed(
            &loaded.program,
            Mode::Inspection,
            Policy::TypedOnly,
            &loaded.module_inputs,
            &mut timings,
        )
        .map_err(diag)?;
        let inspection = prepared
            .inspection()
            .ok_or("missing expression to inspect")?;
        let out = &mut *host.output;
        let write_error = |e: std::io::Error| e.to_string();
        match mode {
            Expression::Type | Expression::Schema => {
                let cached = InspectedExpression::new(
                    &loaded,
                    inspection.clone(),
                    prepared.inspection_action_effects(),
                    prepared.inspection_action_effect_parameters(),
                );
                let result = show_inspection(out, mode, &cached);
                self.inspected = Some(cached);
                result
            }
            Expression::Time | Expression::Present | Expression::View => {
                let started = Instant::now();
                let explicit = matches!(mode, Expression::Present);
                let structured = self.settings.structured(self.interactive, explicit);
                let bounded = self.interactive || explicit || structured;
                let profiled = matches!(mode, Expression::Time);
                let mut runtime = None;
                let value = if bounded {
                    let mut presentation = self.settings.presentation;
                    presentation.profile = profiled;
                    // Both explicit preview and TTY inspection stay bounded.
                    // Plain mode chooses ASCII, never the legacy unbounded renderer.
                    presentation.ascii |= !structured;
                    let shown = prepared
                        .view_presented_with_host_options(
                            host.input,
                            host.stdin,
                            &[],
                            out,
                            self.options,
                            presentation,
                        )
                        .map_err(diag)?;
                    runtime = Some((shown.evaluation, shown.presentation, shown.stats));
                    shown.value
                } else if profiled {
                    let shown = prepared
                        .view_timed_with_host_options(
                            host.input,
                            host.stdin,
                            &[],
                            out,
                            self.options,
                        )
                        .map_err(diag)?;
                    runtime = Some((shown.evaluation, shown.presentation, shown.stats));
                    shown.value
                } else {
                    prepared
                        .view_with_host_options(host.input, host.stdin, &[], out, self.options)
                        .map_err(diag)?
                        .value
                };
                let elapsed = started.elapsed();
                let width = self.settings.presentation.width;
                let type_name = if bounded {
                    preview_type(&inspection.type_name, width)
                } else {
                    Cow::Borrowed(inspection.type_name.as_str())
                };
                if value.contains('\n') || (bounded && value.len() + type_name.len() + 3 > width) {
                    writeln!(out, "{value}\n: {type_name}").map_err(write_error)?;
                } else {
                    writeln!(out, "{value} : {type_name}").map_err(write_error)?;
                }
                if profiled {
                    writeln!(out, "elapsed: {:.3} ms", millis(elapsed)).map_err(write_error)?;
                    writeln!(
                        out,
                        "load/parse: {:.3} ms; resolve: {:.3} ms; infer: {:.3} ms; lower: {:.3} ms",
                        millis(load_time),
                        millis(timings.resolution),
                        millis(timings.inference),
                        millis(timings.elaboration),
                    )
                    .map_err(write_error)?;
                    if let Some((evaluation, presentation, stats)) = runtime {
                        writeln!(
                            out,
                            "evaluate: {:.3} ms; present: {:.3} ms; work: {}/{}; frames: {}",
                            millis(evaluation),
                            millis(presentation),
                            stats.work_used,
                            stats.work_limit,
                            stats.frames,
                        )
                        .map_err(write_error)?;
                        if let Some(bytes) = stats.tracked_peak_bytes {
                            writeln!(
                                out,
                                "tracked peak memory: {bytes} bytes; optimize: {}",
                                if stats.optimized { "on" } else { "off" },
                            )
                            .map_err(write_error)?;
                        }
                    }
                }
                let recorded = if last.text == ";" {
                    format!("{}{}", &original[..last.start], &original[last.end..])
                } else {
                    expression
                };
                self.expressions.push(recorded.trim().into());
                Ok(())
            }
        }
    }

    pub(super) fn submission(&mut self, line: &str, host: &mut Host<'_>) -> Result<(), String> {
        let tokens = self
            .syntax
            .lex(line)
            .map_err(|error| self.lex_diagnostic(error, line))?;
        let terminated = tokens.last().is_some_and(|t| t.text == ";");
        let source = if self.syntax == SyntaxPolicy::Canonical {
            format!("{line}\n")
        } else {
            format!("{line}\n{}\n", if terminated { "" } else { ";" })
        };
        let origin = PathBuf::from(ROOT);
        let snippet = self.snippet(line, 0, source.len(), 0);
        let loaded = match self.candidate(&origin, &source) {
            Ok(loaded) => loaded,
            Err(error) if declaration(&tokens) => {
                return Err(self.load_error(&error, Some(&snippet)))
            }
            Err(_) => return self.expression(line, Expression::View, host),
        };
        if loaded.program.entry.is_none() {
            self.accept(&loaded, origin, source, Some(&snippet))
        } else {
            let diag = |error| self.diagnostic(&loaded, &error, Some(&snippet));
            let prepared = prepare_modules_timed(
                &loaded.program,
                Mode::Script,
                Policy::TypedOnly,
                &loaded.module_inputs,
                &mut Timings::default(),
            )
            .map_err(diag)?;
            // Anonymous actions are executed, never adopted as definitions.
            prepared
                .run_with_host_options(host.input, host.stdin, &[], host.output, self.options)
                .map_err(diag)?;
            Ok(())
        }
    }

    pub(super) fn history(&self, out: &mut dyn Write) -> Result<(), String> {
        for (i, expression) in self.expressions.iter().enumerate() {
            writeln!(out, "{}  {}", i + 1, visible_lines(expression)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(super) fn replay(&mut self, arg: &str, host: &mut Host<'_>) -> Result<(), String> {
        let expression = arg
            .parse::<usize>()
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| self.expressions.get(i).cloned())
            .ok_or("usage: :replay N (an index shown by :history)")?;
        self.expression(&expression, Expression::View, host)
    }

    fn inspection(&mut self) -> Result<&SessionInspection, String> {
        // Re-open the static source graph before reusing typed metadata.
        // Dependency edits must never leave :sig/:scope displaying stale types.
        let loaded = modules::load_repl_parts_with_syntax(ROOT, &self.declarations, self.syntax)
            .map_err(|e| self.load_error(&e, None))?;
        if !self
            .checked
            .as_ref()
            .is_some_and(|snapshot| snapshot.matches_sources(&loaded))
        {
            let checked =
                inspect_session(&loaded).map_err(|e| self.diagnostic(&loaded, &e, None))?;
            self.checked = Some(checked);
        }
        Ok(self.checked.as_ref().expect("verified inspection"))
    }

    pub(super) fn completions(&mut self) -> Vec<String> {
        if self.checked.as_ref().is_none_or(|snapshot| {
            snapshot
                .imports
                .iter()
                .any(|edge| matches!(edge.target, ImportTarget::Source(_)))
        }) {
            // Imported source may have changed while editing a line. Refresh
            // once per prompt, never per key, and retain admitted names on a
            // failed refresh instead of modifying the committed workspace.
            let _ = self.inspection();
        }
        let mut names: Vec<_> = super::commands::names().map(str::to_owned).collect();
        if let Some(snapshot) = &self.checked {
            names.extend(snapshot.bindings.iter().map(|b| b.name.clone()));
            names.extend(
                snapshot
                    .imports
                    .iter()
                    .map(|import| format!("{}.", import.alias)),
            );
        }
        names.sort_unstable();
        names.dedup();
        names
    }

    pub(super) fn signature(&mut self, name: &str, out: &mut dyn Write) -> Result<(), String> {
        let snapshot = self.inspection()?;
        let binding = snapshot
            .bindings
            .iter()
            .find(|binding| binding.name == name)
            .ok_or_else(|| format!("unknown name `{}`", visible(name)))?;
        let effects = binding.symbol.and_then(|id| snapshot.action_effects(id));
        let parameters = binding
            .symbol
            .map_or(&[][..], |id| snapshot.action_effect_parameters(id));
        show_binding_with_effects(out, binding, effects, parameters)
    }

    pub(super) fn documentation(&mut self, name: &str, out: &mut dyn Write) -> Result<(), String> {
        let snapshot = self.inspection()?;
        if let Some(binding) = snapshot
            .bindings
            .iter()
            .find(|binding| binding.name == name)
        {
            if binding.definition.is_some() {
                show_binding(out, binding)?;
                if let Some(location) = &binding.definition {
                    let path = if location.path.file_name().is_some_and(|name| name == ROOT) {
                        ROOT.into()
                    } else {
                        visible(&location.path.to_string_lossy())
                    };
                    writeln!(out, "{path}:{}:{}", location.line, location.column,)
                        .map_err(|e| e.to_string())?;
                }
                if binding.docs.is_empty() {
                    writeln!(out, "No declaration documentation.").map_err(|e| e.to_string())?;
                } else {
                    for doc in &binding.docs {
                        writeln!(out, "{}", visible(&doc.text)).map_err(|e| e.to_string())?;
                    }
                }
                return Ok(());
            }
        }
        let builtin = if let Some((alias, member)) = name.split_once('.') {
            snapshot
                .imports
                .iter()
                .find(|import| import.alias == alias)
                .and_then(|import| match &import.target {
                    ImportTarget::Native(native) => Some(format!("{native}.{member}")),
                    ImportTarget::Source(_) => None,
                })
        } else {
            None
        };
        if let Some(doc) =
            flux_lang::builtin_documentation(Some(builtin.as_deref().unwrap_or(name)))
        {
            writeln!(out, "{doc}").map_err(|e| e.to_string())
        } else {
            Err(format!("no documentation for `{}`", visible(name)))
        }
    }

    pub(super) fn scope(&mut self, out: &mut dyn Write) -> Result<(), String> {
        for binding in &self.inspection()?.bindings {
            show_binding(out, binding)?;
        }
        Ok(())
    }

    pub(super) fn modules(&mut self, out: &mut dyn Write) -> Result<(), String> {
        let mut imports: Vec<_> = self.inspection()?.imports.iter().collect();
        imports.sort_by(|a, b| a.alias.cmp(&b.alias));
        for import in imports {
            let (kind, path) = match &import.target {
                ImportTarget::Native(name) => ("native", visible(name)),
                ImportTarget::Source(path) => ("source", visible(&path.to_string_lossy())),
            };
            writeln!(out, "{}  {kind}  {path}", import.alias).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn show_inspection(
    out: &mut dyn Write,
    mode: Expression,
    inspected: &InspectedExpression,
) -> Result<(), String> {
    let inspection = &inspected.value;
    let description = if matches!(mode, Expression::Schema) {
        inspection
            .schema
            .as_ref()
            .ok_or_else(|| format!(":schema expects a table; found {}", inspection.type_name))?
    } else {
        &inspection.type_name
    };
    let suffix = if matches!(mode, Expression::Type) {
        action_effect_suffix(
            inspected.action_effects.as_deref(),
            &inspected.action_effect_parameters,
        )
    } else {
        String::new()
    };
    writeln!(out, "{description}{suffix}").map_err(|error| error.to_string())
}

fn show_binding(out: &mut dyn Write, binding: &InspectionBinding) -> Result<(), String> {
    show_binding_with_effects(out, binding, None, &[])
}

fn show_binding_with_effects(
    out: &mut dyn Write,
    binding: &InspectionBinding,
    action_effects: Option<&[String]>,
    action_effect_parameters: &[(usize, String)],
) -> Result<(), String> {
    let kind = match binding.kind {
        MemberKind::Callable(n) => format!("callable/{n}"),
        MemberKind::Constructor(n) => format!("constructor/{n}"),
        MemberKind::Value => "value".into(),
        MemberKind::Record => "record".into(),
        MemberKind::Sum => "sum".into(),
    };
    let name = visible(&binding.name);
    match &binding.signature {
        Some(signature) => {
            let effects = action_effect_suffix(action_effects, action_effect_parameters);
            writeln!(out, "{name} : {}  [{kind}]{effects}", visible(signature))
        }
        None => writeln!(out, "{name}  [{kind}]"),
    }
    .map_err(|e| e.to_string())
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn preview_type(name: &str, width: usize) -> Cow<'_, str> {
    // Unlike a preview suffix, the explicit :type command retains the
    // whole signature. Reserve two columns for the separate ': ' gutter.
    let available = width.saturating_sub(2);
    if name.len() <= available {
        return Cow::Borrowed(name);
    }
    let mut end = available.saturating_sub(3);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    Cow::Owned(format!("{}...", &name[..end]))
}

/// Choose declaration diagnostics based on the outer source shape; a local
/// binding inside a valid expression block is not itself a submission.
pub(super) fn declaration(tokens: &[lexer::Token]) -> bool {
    if tokens
        .first()
        .is_some_and(|t| matches!(t.text.as_str(), "<<" | ">>"))
    {
        return true;
    }
    let name = |t: &lexer::Token| {
        t.text
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_lowercase)
            && t.text
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    };
    let arity_header = matches!(tokens, [head, slash, count, ..]
        if name(head) && slash.text == "/" && head.end == slash.start && slash.end == count.start);
    let unary_header = matches!(tokens, [head, marker, ..]
        if name(head) && matches!(marker.text.as_str(), "=>" | ":" | ":#"));
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate() {
        match token.text.as_str() {
            ":=" | "::" if depth == 0 => return true,
            "=>" if depth == 0 => {
                let fields = i == 1
                    && matches!(&tokens[i + 1..], [field, assignment, ..]
                        if name(field) && assignment.text == ":=");
                return arity_header || unary_header && !fields;
            }
            ";" if depth == 0 => return false,
            "{" | "!{" | "!^{" | "#{" | ".{" | "{." | "?{" | "|{" | "^{" | "&{" | "@{" | "["
            | "#[" | "(" => depth += 1,
            "}" | "]" | ")" => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::Cursor,
        sync::atomic::{AtomicU64, Ordering},
    };

    fn step(session: &mut Session, command: &str, output: &mut Vec<u8>) -> Result<bool, String> {
        session.dispatch(
            command,
            &mut Host {
                input: &mut flux_lang::FsInput,
                stdin: &mut Cursor::new(b""),
                output,
            },
        )
    }

    #[test]
    fn transactions_and_introspection_do_not_run_initializers() {
        let mut session = Session::historical(RuntimeOptions::default(), false);
        let mut out = Vec::new();
        step(
            &mut session,
            "alive := 8z;\n--- A checked function.\nsquare(x:z):z := * x x;",
            &mut out,
        )
        .unwrap();
        step(&mut session, "boom := / 1 0;", &mut out).unwrap();
        assert!(step(&mut session, "failed:s := 9;", &mut out).is_err());
        assert!(step(&mut session, "<< \"no-module.flx\" : ghost;", &mut out).is_err());
        step(&mut session, ":doc square", &mut out).unwrap();
        step(&mut session, ":sig alive", &mut out).unwrap();
        step(&mut session, ":type boom", &mut out).unwrap();
        step(&mut session, ":modules", &mut out).unwrap();
        assert!(step(&mut session, ":sig failed", &mut out).is_err());
        assert!(step(&mut session, "alive", &mut out)
            .unwrap_err()
            .contains("zero"));
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("square : z->z  [callable/1]"), "{text}");
        assert!(text.contains("A checked function."), "{text}");
        assert!(text.contains("alive : z  [value]"), "{text}");
        assert!(!text.contains("ghost"), "{text}");
    }

    #[test]
    fn inspection_caches_follow_imported_source_edits() {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let temp = Temp(std::env::temp_dir().join(format!(
            "flux-repl-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed),
        )));
        fs::create_dir(&temp.0).unwrap();
        let dependency = temp.0.join("lib.flx");
        let importer = temp.0.join("root.flx");
        fs::write(&dependency, ">> (n); n:z := 1z;").unwrap();
        fs::write(&importer, "<< \"./lib.flx\" : l;").unwrap();
        let mut session = Session::historical(RuntimeOptions::default(), false);
        let mut out = Vec::new();
        step(
            &mut session,
            &format!(":load \"{}\"", importer.display()),
            &mut out,
        )
        .unwrap();
        for _ in 0..2 {
            step(&mut session, ":type l.n", &mut out).unwrap();
        }
        assert!(session.inspected.is_some());
        fs::write(&dependency, ">> (n); n:s := \"x\";").unwrap();
        step(&mut session, ":type l.n", &mut out).unwrap();
        step(&mut session, ":sig l.n", &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.ends_with("\nz\nz\ns\nl.n : s  [value]\n"), "{text}");

        fs::write(&dependency, ">> (m); m:z := 2z;").unwrap();
        let names = session.completions();
        assert!(names.iter().any(|name| name == "l.m"));
        assert!(!names.iter().any(|name| name == "l.n"));
        fs::write(&dependency, "invalid Flux source").unwrap();
        assert_eq!(session.completions(), names);
    }

    #[test]
    fn checked_action_bounds_follow_imported_source_edits() {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let temp = Temp(std::env::temp_dir().join(format!(
            "flux-repl-action-bounds-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed),
        )));
        fs::create_dir(&temp.0).unwrap();
        let dependency = temp.0.join("lib.flx");
        let importer = temp.0.join("root.flx");
        fs::write(&importer, "<< \"./lib.flx\" : l\n").unwrap();
        let write_plan = |annotation: &str| {
            fs::write(
                &dependency,
                format!(">> plan\nplan : {annotation} (()^ioerr) := print \"not forced\"\n"),
            )
            .unwrap();
        };
        write_plan("!{console_output,file_read}");
        let mut session =
            Session::with_syntax(RuntimeOptions::default(), false, SyntaxPolicy::Canonical);
        let mut output = Vec::new();
        step(
            &mut session,
            &format!(":load \"{}\"", importer.display()),
            &mut output,
        )
        .unwrap();
        let query = |session: &mut Session| {
            let mut output = Vec::new();
            step(session, ":type l.plan", &mut output)?;
            step(session, ":sig l.plan", &mut output)?;
            Ok::<_, String>(String::from_utf8(output).unwrap())
        };
        let old = query(&mut session).unwrap();
        assert_eq!(old, query(&mut session).unwrap());
        assert!(old
            .lines()
            .all(|line| line.ends_with("[action effects: {file_read, console_output}]")));

        // An invalid edit cannot return a previously checked annotation.
        write_plan("!{}");
        let error = query(&mut session).unwrap_err();
        assert!(error.contains("not listed"), "{error}");
        let error = step(&mut session, ":sig l.plan", &mut output).unwrap_err();
        assert!(error.contains("not listed"), "{error}");

        write_plan("!{console_output}");
        let updated = query(&mut session).unwrap();
        assert!(updated
            .lines()
            .all(|line| line.ends_with("[action effects: {console_output}]")));
        write_plan("!");
        let unannotated = query(&mut session).unwrap();
        assert!(!unannotated.contains("action effects"), "{unannotated}");
        assert!(!unannotated.contains("not forced"), "{unannotated}");
    }

    #[test]
    fn interactive_diagnostic_uses_original_snippet_coordinates() {
        let mut session = Session::historical(RuntimeOptions::default(), true);
        let error = step(&mut session, ":type + 1", &mut Vec::new()).unwrap_err();
        assert!(error.contains("<repl>:1:4"), "{error}");
        assert!(error.contains("+ 1") && !error.contains("!{"), "{error}");
        assert!(
            !error.lines().any(|line| line.trim_end().ends_with('}')),
            "{error}"
        );
    }

    #[test]
    fn history_contains_only_successes_and_reset_does_not_replay_effects() {
        let mut session = Session::historical(RuntimeOptions::default(), false);
        let mut out = Vec::new();
        step(&mut session, "n := 5z", &mut out).unwrap();
        step(&mut session, ":set precision 8", &mut out).unwrap();
        step(&mut session, "n", &mut out).unwrap();
        step(&mut session, "! print \"once\"", &mut out).unwrap();
        assert!(step(&mut session, "/ 1 0", &mut out).is_err());
        step(&mut session, ":reset", &mut out).unwrap();
        assert!(step(&mut session, "n", &mut out).is_err());
        step(&mut session, ":history", &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("1  n\n2  ! print \"once\""), "{text}");
        assert_eq!(text.lines().filter(|line| *line == "once").count(), 1);
        assert_eq!(session.settings.presentation.precision, Some(8));
    }

    #[test]
    fn history_never_echoes_controls_from_unevaluated_comments() {
        let mut session = Session::historical(RuntimeOptions::default(), false);
        let mut out = Vec::new();
        let original = "12 -- \u{1b}[2J";
        step(&mut session, original, &mut out).unwrap();
        step(&mut session, ":history", &mut out).unwrap();
        step(&mut session, ":replay 1", &mut out).unwrap();
        assert_eq!(session.expressions, [original, original]);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "12 : z\n1  12 -- \\u{1b}[2J\n12 : z\n"
        );
        assert_eq!(visible("a\u{202e}b"), "a\\u{202e}b");
    }

    #[test]
    fn plain_view_is_still_bounded_and_safe() {
        let mut session = Session::historical(RuntimeOptions::default(), false);
        let mut out = Vec::new();
        step(&mut session, ":set display plain", &mut out).unwrap();
        step(&mut session, ":view .. 1 10000", &mut out).unwrap();
        step(&mut session, ":view \"\\u{001b}[2J\"", &mut out).unwrap();
        let output = String::from_utf8(out).unwrap();
        assert!(output.len() < 1024, "{output}");
        assert!(!output.contains('\u{1b}'), "{output}");
    }
}
