use super::{render, Category, Diagnostic, Related, Span};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct InteractiveContext {
    pub primary: Span,
    pub related: Vec<Related>,
    pub expected: Option<String>,
    pub actual: Option<String>,
    pub suggestion: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Detail {
    structured: Option<Diagnostic>,
    interactive: Option<InteractiveContext>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error {
    pub start: usize,
    pub message: String,
    detail: Option<Box<Detail>>,
}
impl Error {
    pub fn new(start: usize, message: impl Into<String>) -> Self {
        Self {
            start,
            message: message.into(),
            detail: None,
        }
    }

    pub fn structured(&self) -> Option<&Diagnostic> {
        self.detail.as_deref()?.structured.as_ref()
    }

    pub(crate) fn from_diagnostic(detail: Diagnostic) -> Self {
        Self {
            start: detail.primary.start,
            message: format!("{}: {}", detail.category.code(), detail.message),
            detail: Some(Box::new(Detail {
                structured: Some(detail),
                interactive: None,
            })),
        }
    }

    pub(crate) fn with_category(mut self, category: Category, message: String) -> Self {
        let diagnostic = Diagnostic::new(category, Span::at(self.start), message);
        self.message = format!("{}: {}", diagnostic.category.code(), diagnostic.message);
        self.detail.get_or_insert_with(Box::default).structured = Some(diagnostic);
        self
    }

    pub(crate) fn with_excerpt(mut self, end: usize) -> Self {
        self.detail.get_or_insert_with(Box::default).interactive = Some(InteractiveContext {
            primary: Span::new(self.start, end.max(self.start)),
            related: Vec::new(),
            expected: None,
            actual: None,
            suggestion: None,
        });
        self
    }

    fn context_mut(&mut self) -> Option<&mut InteractiveContext> {
        self.detail.as_deref_mut()?.interactive.as_mut()
    }

    pub(crate) fn with_expected(
        mut self,
        expected: impl Into<String>,
        actual: impl Into<String>,
    ) -> Self {
        if let Some(context) = self.context_mut() {
            context.expected = Some(expected.into());
            context.actual = Some(actual.into());
        }
        self
    }

    pub(crate) fn with_note(mut self, span: Span, label: impl Into<String>) -> Self {
        if let Some(context) = self.context_mut() {
            context.related.push(Related {
                span,
                label: label.into(),
            });
        }
        self
    }

    pub(crate) fn with_help(mut self, suggestion: impl Into<String>) -> Self {
        if let Some(context) = self.context_mut() {
            context.suggestion = Some(suggestion.into());
        }
        self
    }

    pub(crate) fn offset_by(mut self, base: usize) -> Self {
        self.start = self.start.saturating_add(base);
        let shift = |span: &mut Span| {
            span.start = span.start.saturating_add(base);
            span.end = span.end.saturating_add(base);
        };
        if let Some(detail) = self.detail.as_deref_mut() {
            let structured = detail
                .structured
                .iter_mut()
                .map(|d| (&mut d.primary, &mut d.related));
            let interactive = detail
                .interactive
                .iter_mut()
                .map(|d| (&mut d.primary, &mut d.related));
            for (span, related) in structured.chain(interactive) {
                shift(span);
                for related in related {
                    shift(&mut related.span);
                }
            }
        }
        self
    }

    pub(crate) fn context(&self) -> Option<&InteractiveContext> {
        self.detail.as_deref()?.interactive.as_ref()
    }

    /// Render a human-readable diagnostic with a terminal-safe source excerpt.
    /// Plain script diagnostics and the structured diagnostic API are unchanged.
    pub fn diagnostic_interactive(&self, path: &str, source: &str) -> String {
        self.diagnostic_interactive_with(|offset| Some((path, source, offset)))
    }

    /// Render an interactive diagnostic in original source coordinates chosen
    /// by the caller. Use the same source slice for two offsets in one source.
    pub fn diagnostic_interactive_with<'a>(
        &self,
        locate: impl Fn(usize) -> Option<(&'a str, &'a str, usize)>,
    ) -> String {
        render::interactive(self, locate)
    }

    pub fn diagnostic(&self, path: &str, source: &str) -> String {
        self.diagnostic_with(|offset| Some((path, source, offset)))
    }

    /// Render global byte offsets against their original source, including
    /// notes whose source file differs from the primary error.
    pub fn diagnostic_with<'a>(
        &self,
        locate: impl Fn(usize) -> Option<(&'a str, &'a str, usize)>,
    ) -> String {
        let Some((path, source, offset)) = locate(self.start) else {
            return self.message.clone();
        };
        let (position, line, column) = render::coordinates(source, offset);
        let mut result = format!("{path}:{line}:{column}: {}", self.message);
        if let Some(detail) = self.structured() {
            let line_start = source[..position].rfind('\n').map_or(0, |end| end + 1);
            let line_end = source[position..]
                .find('\n')
                .map_or(source.len(), |end| position + end);
            let end = offset
                .saturating_add(detail.primary.end.saturating_sub(self.start))
                .min(line_end);
            if let Some(mark) = source.get(position..end).filter(|s| !s.is_empty()) {
                result.push_str(&format!(
                    "\n  {}\n  {}{}",
                    &source[line_start..line_end],
                    " ".repeat(column - 1),
                    "^".repeat(mark.chars().count().min(120)),
                ));
            }
            for (kind, value) in [
                ("expected", &detail.expected),
                ("actual", &detail.actual),
                ("constraint", &detail.constraint),
            ] {
                if let Some(value) = value {
                    result.push_str(&format!("\n  {kind}: {value}"));
                }
            }
            for related in &detail.related {
                if let Some((path, source, offset)) = locate(related.span.start) {
                    let (_, line, column) = render::coordinates(source, offset);
                    result.push_str(&format!(
                        "\n  note: {path}:{line}:{column}: {}",
                        related.label
                    ));
                } else {
                    result.push_str(&format!("\n  note: {}", related.label));
                }
            }
            if let Some(suggestion) = &detail.suggestion {
                result.push_str(&format!("\n  help: {suggestion}"));
            }
        }
        result
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    #[test]
    fn mapped_diagnostic_preserves_cross_file_notes_and_byte_ranges() {
        use crate::diagnostic::{Category, Diagnostic, Related, Span};

        let mut detail = Diagnostic::new(Category::Type, Span::new(103, 106), "wrong type");
        detail.related.push(Related {
            label: "declared here".into(),
            span: Span::at(203),
        });
        let display = detail.into_error().diagnostic_with(|offset| match offset {
            100..=106 => Some(("app.flx", "x;\néa;", offset - 100)),
            200..=205 => Some(("lib.flx", "x;\né;", offset - 200)),
            _ => None,
        });
        assert!(display.starts_with("app.flx:2:1: E0200:"), "{display}");
        assert!(display.contains("\n  éa;\n  ^^"), "{display}");
        assert!(
            display.ends_with("note: lib.flx:2:1: declared here"),
            "{display}"
        );
    }
}
