//! Path-based compilation and execution.
use crate::{eval, modules, parser::SyntaxPolicy, semantic, Error, RuntimeOptions};

/// Failure from a path-based frontend or runtime operation.
#[derive(Debug)]
pub enum PathError {
    Load(modules::LoadError),
    Semantic { error: Error, rendered: String },
}

impl PathError {
    pub(crate) fn require_canonical(
        path: &std::path::Path,
        syntax: SyntaxPolicy,
    ) -> Result<(), Self> {
        syntax.require_canonical(0).map_err(|error| {
            Self::Load(modules::LoadError {
                error,
                sources: modules::SourceMap::default(),
                path: path.to_owned(),
            })
        })
    }

    pub fn diagnostic(&self) -> String {
        match self {
            Self::Load(error) => error.diagnostic(),
            Self::Semantic { rendered, .. } => rendered.clone(),
        }
    }

    pub fn semantic(loaded: &modules::LoadedProgram, error: Error) -> Self {
        let rendered = loaded.diagnostic(&error);
        Self::Semantic { error, rendered }
    }
}

impl From<modules::LoadError> for PathError {
    fn from(error: modules::LoadError) -> Self {
        Self::Load(error)
    }
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.diagnostic())
    }
}

impl std::error::Error for PathError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Load(error) => Some(error),
            Self::Semantic { error, .. } => Some(error),
        }
    }
}

fn prepare_path(loaded: &modules::LoadedProgram) -> Result<semantic::Prepared<'_>, PathError> {
    semantic::prepare_modules(
        &loaded.program,
        semantic::Mode::Script,
        semantic::Policy::TypedOnly,
        &loaded.module_inputs,
    )
    .map_err(|error| PathError::semantic(loaded, error))
}

/// Load and type-check a canonical file and its local dependency graph without evaluating.
pub fn check_path(path: impl AsRef<std::path::Path>) -> Result<modules::LoadedProgram, PathError> {
    let loaded = modules::load(path)?;
    prepare_path(&loaded)?;
    Ok(loaded)
}

/// Compatibility wrapper; rejects historical syntax without loading.
#[deprecated(note = "use check_path; historical syntax now requires migration")]
pub fn check_path_with_syntax(
    path: impl AsRef<std::path::Path>,
    syntax: SyntaxPolicy,
) -> Result<modules::LoadedProgram, PathError> {
    PathError::require_canonical(path.as_ref(), syntax)?;
    check_path(path)
}

/// Check the complete canonical graph and return the root module's explicit public interface.
pub fn interface_path(
    path: impl AsRef<std::path::Path>,
) -> Result<semantic::ModuleInterface, PathError> {
    let loaded = modules::load(path)?;
    let interfaces = semantic::check_module_interfaces(&loaded.program, &loaded.module_inputs)
        .map_err(|error| PathError::semantic(&loaded, error))?;
    interfaces
        .into_iter()
        .find(|interface| interface.path == loaded.root)
        .ok_or_else(|| PathError::semantic(&loaded, Error::new(0, "missing root module interface")))
}

/// Compatibility wrapper; rejects historical syntax without loading.
#[deprecated(note = "use interface_path; historical syntax now requires migration")]
pub fn interface_path_with_syntax(
    path: impl AsRef<std::path::Path>,
    syntax: SyntaxPolicy,
) -> Result<semantic::ModuleInterface, PathError> {
    PathError::require_canonical(path.as_ref(), syntax)?;
    interface_path(path)
}

/// Load, check and execute one canonical file using typed HIR.
pub fn run_path(path: impl AsRef<std::path::Path>) -> Result<eval::Output, PathError> {
    run_path_with_options(path, RuntimeOptions::default())
}

/// Compatibility wrapper; rejects historical syntax without executing.
#[deprecated(note = "use run_path; historical syntax now requires migration")]
pub fn run_path_with_syntax(
    path: impl AsRef<std::path::Path>,
    syntax: SyntaxPolicy,
) -> Result<eval::Output, PathError> {
    PathError::require_canonical(path.as_ref(), syntax)?;
    run_path(path)
}

/// Load, check and run a canonical file with explicit host resources and optimization policy.
pub fn run_path_with_options(
    path: impl AsRef<std::path::Path>,
    options: RuntimeOptions,
) -> Result<eval::Output, PathError> {
    let loaded = modules::load(path)?;
    prepare_path(&loaded)?
        .run_with_options(options)
        .map_err(|error| PathError::semantic(&loaded, error))
}

/// Compatibility wrapper; rejects historical syntax without executing.
#[deprecated(note = "use run_path_with_options; historical syntax now requires migration")]
pub fn run_path_with_options_and_syntax(
    path: impl AsRef<std::path::Path>,
    options: RuntimeOptions,
    syntax: SyntaxPolicy,
) -> Result<eval::Output, PathError> {
    PathError::require_canonical(path.as_ref(), syntax)?;
    run_path_with_options(path, options)
}
