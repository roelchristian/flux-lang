//! Structured semantic diagnostics shared by the compiler and typed runtime.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}
impl Span {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
    pub const fn at(start: usize) -> Self {
        Self::new(start, start)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Category {
    Resolution,
    Type,
    InvalidHir,
    MigrationBoundary,
    IncompatibleError,
    ResultNeedsHandling,
    RuntimeDomain,
    RuntimeInvariant,
    RuntimeOperational,
}
impl Category {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Resolution => "E0100",
            Self::Type => "E0200",
            Self::InvalidHir => "E0300",
            Self::MigrationBoundary => "E0400",
            Self::IncompatibleError => "E0402",
            Self::ResultNeedsHandling => "E0401",
            Self::RuntimeDomain => "R0001",
            Self::RuntimeInvariant => "R0002",
            Self::RuntimeOperational => "R0101",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Related {
    pub span: Span,
    pub label: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Severity {
    Error,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diagnostic {
    pub category: Category,
    pub severity: Severity,
    pub primary: Span,
    pub related: Vec<Related>,
    pub message: String,
    pub expected: Option<String>,
    pub actual: Option<String>,
    pub constraint: Option<String>,
    pub suggestion: Option<String>,
}
impl Diagnostic {
    pub fn new(category: Category, primary: Span, message: impl Into<String>) -> Self {
        Self {
            category,
            severity: Severity::Error,
            primary,
            related: Vec::new(),
            message: message.into(),
            expected: None,
            actual: None,
            constraint: None,
            suggestion: None,
        }
    }
    pub fn into_error(self) -> crate::Error {
        crate::Error::from_diagnostic(self)
    }
}

pub(crate) mod error;
mod render;
pub(crate) mod source_map;
