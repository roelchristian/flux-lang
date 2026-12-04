use crate::support::{script_command, semantic_options, with_semantic_stack, TempDir};
use flux_lang::{run_source_with_options, ExecutionBackend};
use std::{
    cell::OnceCell,
    path::Path,
    process::{Command, Output},
};

pub(super) struct Script {
    source: String,
    prefix: String,
    directory: OnceCell<TempDir>,
    entry: &'static str,
}

impl Script {
    pub(super) fn new(prefix: &str, entry: &'static str, source: &str) -> Self {
        Self {
            source: source.to_owned(),
            prefix: prefix.to_owned(),
            directory: OnceCell::new(),
            entry,
        }
    }

    pub(super) fn canonical(prefix: &str, entry: &'static str, source: &str) -> Self {
        Self::new(prefix, entry, source)
    }

    pub(super) fn path(&self) -> &Path {
        self.directory
            .get_or_init(|| TempDir::with_script(&self.prefix, self.entry, &self.source))
            .path()
    }

    pub(super) fn write(&self, filename: &str, source: &str) {
        self.path();
        self.directory.get().unwrap().write(filename, source);
    }

    pub(super) fn command(&self, mode: Option<&str>) -> Command {
        script_command(self.path(), mode, self.entry)
    }

    pub(super) fn run(&self, mode: Option<&str>) -> Output {
        self.command(mode).output().expect("invoke Flux")
    }

    pub(super) fn check_hir(&self) {
        let out = self.run(Some("check"));
        assert!(
            out.status.success() && out.stdout.is_empty(),
            "check: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let out = self.run(Some("hir"));
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains("HirProgram"),
            "hir: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    pub(super) fn accepts(&self, expected: &str) {
        // Materialised fixtures retain the complete CLI matrix: they may have
        // imports, changed source on disk, cwd-sensitive input or host effects.
        if self.directory.get().is_none() {
            let source = self.source.as_str();
            let entry = self.entry;
            with_semantic_stack(move || {
                let result = ExecutionBackend::Default
                    .during(|| run_source_with_options(source, semantic_options()))
                    .unwrap_or_else(|error| panic!("{}", error.diagnostic(entry, source)));
                assert_eq!(result.status, 0, "script returned nonzero status");
                assert_eq!(result.stdout, expected, "source fixture:\n{source}");
            });
            return;
        }
        for mode in [Some("check"), Some("hir"), Some("run-hir"), None] {
            let out = self.run(mode);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success() && stderr.is_empty(),
                "{mode:?}: {stderr}"
            );
            match mode {
                Some("check") => assert!(stdout.is_empty(), "{stdout}"),
                Some("hir") => assert!(stdout.contains("HirProgram"), "{stdout}"),
                _ => assert_eq!(stdout, expected, "{mode:?}"),
            }
        }
    }
}

pub(super) fn rejects(script: &Script, source: &str, words: &[&str]) {
    let rejection = if script.directory.get().is_none() {
        crate::support::semantic::source_rejection(&script.source)
    } else {
        None
    };
    let error = if let Some(error) = rejection {
        error.diagnostic(script.entry, &script.source)
    } else {
        // Local, unknown and exported module interfaces need the path loader's
        // diagnostics; materialised fixtures also keep their authored file state.
        let out = script.run(Some("check"));
        assert!(!out.status.success() && out.stdout.is_empty(), "{source}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    assert!(
        words.iter().all(|word| error.contains(word)),
        "expected {words:?}: {error}"
    );
}
