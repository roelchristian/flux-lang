mod builtins;
mod documentation;
pub(crate) mod formatter;
mod migration;
mod ordo;
mod source_layout;
pub use builtins::builtin_documentation;
pub use documentation::{documentation_comments, DocComment};
pub use migration::{
    migrate_current, migrate_current_graph, migrate_path, MigrationFile, MigrationGraph,
    MigrationTarget,
};
#[allow(deprecated)]
pub use source_layout::{
    format_path, format_path_with_syntax, format_source, format_source_with_syntax,
};

#[cfg(test)]
pub(crate) use source_layout::format_source_for_fixture;
