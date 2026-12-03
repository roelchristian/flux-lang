//! Historical source-selection policy for nonexecuting, checked migration.
use crate::{
    modules::{load_graph, GraphReader, LoadError, LoadedProgram, RootIdentity},
    parser::{MigrationProfile, ModuleSyntax},
    Error,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

struct Reader {
    root: MigrationProfile,
    dependency: MigrationProfile,
    overlays: Option<HashMap<PathBuf, Arc<str>>>,
}

impl Reader {
    fn uniform(profile: MigrationProfile) -> Self {
        Self {
            root: profile,
            dependency: profile,
            overlays: None,
        }
    }
}

impl GraphReader for Reader {
    fn syntax(&self, source: &str, base: usize, is_root: bool) -> Result<ModuleSyntax, Error> {
        let profile = if is_root { self.root } else { self.dependency };
        ModuleSyntax::migration(source, base, profile)
    }

    fn source_override(&self, path: &Path) -> Option<Arc<str>> {
        self.overlays.as_ref()?.get(path).cloned()
    }

    fn graph_metadata(&self) -> bool {
        self.overlays.is_some()
    }
}

fn parse(
    path: &Path,
    identity: RootIdentity,
    source: Option<&str>,
    formatting: bool,
    profile: MigrationProfile,
) -> Result<LoadedProgram, LoadError> {
    load_graph(
        path,
        identity,
        source,
        formatting,
        Some(&Reader::uniform(profile)),
    )
}

pub(super) fn load_historical_for_migration(
    path: impl AsRef<Path>,
    formatting: bool,
) -> Result<LoadedProgram, LoadError> {
    parse(
        path.as_ref(),
        RootIdentity::File,
        None,
        formatting,
        MigrationProfile::Concordia,
    )
}

pub(super) fn load_for_numerus_migration(path: &Path) -> Result<LoadedProgram, LoadError> {
    parse(
        path,
        RootIdentity::File,
        None,
        true,
        MigrationProfile::PreNumerus,
    )
}

pub(super) fn load_migration_graph(
    path: &Path,
    profile: MigrationProfile,
    overlays: HashMap<PathBuf, Arc<str>>,
) -> Result<LoadedProgram, LoadError> {
    let reader = Reader {
        overlays: Some(overlays),
        ..Reader::uniform(profile)
    };
    load_graph(path, RootIdentity::File, None, false, Some(&reader))
}

pub(super) fn load_virtual_historical_for_migration(
    path: &Path,
    source: &str,
) -> Result<LoadedProgram, LoadError> {
    parse(
        path,
        RootIdentity::Virtual,
        Some(source),
        false,
        MigrationProfile::Concordia,
    )
}

pub(super) fn load_virtual_for_pre_numerus_migration(
    path: &Path,
    source: &str,
) -> Result<LoadedProgram, LoadError> {
    parse(
        path,
        RootIdentity::Virtual,
        Some(source),
        false,
        MigrationProfile::PreNumerus,
    )
}

pub(super) fn load_ordo_for_migration(
    path: &Path,
    overlay: Option<&str>,
) -> Result<LoadedProgram, LoadError> {
    let reader = Reader {
        root: MigrationProfile::Ordo,
        dependency: if overlay.is_some() {
            MigrationProfile::Ordo
        } else {
            MigrationProfile::PreNumerus
        },
        overlays: None,
    };
    load_graph(path, RootIdentity::Virtual, overlay, false, Some(&reader))
}

pub(super) fn load_vicinia_for_migration(path: &Path) -> Result<LoadedProgram, LoadError> {
    parse(
        path,
        RootIdentity::Virtual,
        None,
        false,
        MigrationProfile::Vicinia,
    )
}

pub(super) fn load_pre_textus_for_migration(
    path: &Path,
    overlay: Option<&str>,
) -> Result<LoadedProgram, LoadError> {
    parse(
        path,
        RootIdentity::Virtual,
        overlay,
        false,
        MigrationProfile::PreTextus,
    )
}
