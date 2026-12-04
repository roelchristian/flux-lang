use crate::support::{
    configure_execution, piped_output, script_command, semantic_options, with_semantic_stack,
    TempDir,
};
use flux_lang::{
    parser,
    semantic::{prepare, Mode},
    ExecutionBackend, FsInput,
};
use std::{cell::OnceCell, io::Cursor, path::Path, process::Output};

/// Source fixtures stay in memory unless their test needs files or a CLI route.
pub(super) struct Fixture {
    source: String,
    directory: OnceCell<TempDir>,
}

impl Fixture {
    pub(super) fn new(source: &str) -> Self {
        Self {
            source: source.to_owned(),
            directory: OnceCell::new(),
        }
    }

    pub(super) fn canonical(source: &str) -> Self {
        Self::new(source)
    }

    pub(super) fn path(&self) -> &Path {
        self.directory
            .get_or_init(|| TempDir::with_script("flux-language", "main.flx", &self.source))
            .path()
    }

    pub(super) fn write(&self, filename: &str, source: &str) {
        self.path();
        self.directory.get().unwrap().write(filename, source);
    }

    pub(super) fn cli(&self, mode: &str, input: &str) -> Output {
        piped_output(
            &mut script_command(
                self.path(),
                Some(mode).filter(|mode| !mode.is_empty()),
                "main.flx",
            ),
            input.as_bytes(),
        )
    }

    pub(super) fn accepts(&self, input: &str, expected: &str) {
        // Tests that materialise files retain admission/introspection/CLI route
        // coverage: they may depend on module loading, cwd or host behaviour.
        if self.directory.get().is_some() {
            self.accepts_in_modes(input, expected, &["check", "hir", "run-hir", ""]);
            return;
        }
        self.accepts_source(input, expected);
    }

    pub(super) fn accepts_with_policies(&self, expected: &str) {
        if self.directory.get().is_some() {
            canonical_execution_matrix(self, &[], |output| {
                assert!(
                    output.status.success() && output.stderr.is_empty(),
                    "{output:?}"
                );
                assert_eq!(output.stdout, expected.as_bytes());
            });
        } else {
            accepts_with_policies(&self.source, expected);
        }
    }

    fn accepts_source(&self, input: &str, expected: &str) {
        // Borrow only source and console data: Fixture's lazy directory is not
        // shared with the worker, and all runtime policy is selected inside it.
        let source = self.source.as_str();
        with_semantic_stack(move || {
            let diagnostic = |error: flux_lang::Error| error.diagnostic("main.flx", source);
            let program =
                parser::parse(source).unwrap_or_else(|error| panic!("{}", diagnostic(error)));
            let prepared = prepare(&program, Mode::Script)
                .unwrap_or_else(|error| panic!("{}", diagnostic(error)));
            let mut stdout = Vec::new();
            let result = ExecutionBackend::Default.during(|| {
                prepared.run_with_host_options(
                    &mut FsInput,
                    &mut Cursor::new(input.as_bytes()),
                    &[],
                    &mut stdout,
                    semantic_options(),
                )
            });
            let result = result.unwrap_or_else(|error| panic!("{}", diagnostic(error)));
            assert_eq!(result.status, 0, "script returned nonzero status");
            assert_eq!(
                String::from_utf8(stdout).expect("Flux output is UTF-8"),
                expected,
                "source fixture:\n{source}",
            );
        });
    }

    fn accepts_in_modes(&self, input: &str, expected: &str, modes: &[&str]) {
        for &mode in modes {
            let out = self.cli(
                mode,
                if mode == "check" || mode == "hir" {
                    ""
                } else {
                    input
                },
            );
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success() && stderr.is_empty(),
                "{mode}: {stderr}"
            );
            match mode {
                "check" => assert!(stdout.is_empty(), "{stdout}"),
                "hir" => assert!(stdout.contains("HirProgram"), "{stdout}"),
                _ => assert_eq!(stdout, expected, "{mode}"),
            }
        }
    }
}

/// Compile and execute ordinary standalone semantics once in process.
pub(super) fn accepts_canonical_script(source: &str, expected: &str) {
    Fixture::canonical(source).accepts("", expected);
}

/// Execute in both CLI runners with the optimized and generic runtime policies.
pub(super) fn canonical_execution_matrix(
    fixture: &Fixture,
    limits: &[(&str, &str)],
    mut assert_output: impl FnMut(Output),
) {
    for mode in ["", "run-hir"] {
        for generic in [false, true] {
            let mut command = script_command(
                fixture.path(),
                Some(mode).filter(|mode| !mode.is_empty()),
                "main.flx",
            );
            configure_execution(&mut command, generic, limits);
            assert_output(command.output().expect("invoke Flux CLI"));
        }
    }
}

/// Require successful admission before checking a budgeted runtime result.
fn canonical_admitted(source: &str) -> Fixture {
    let fixture = Fixture::canonical(source);
    let checked = fixture.cli("check", "");
    assert!(
        checked.status.success() && checked.stderr.is_empty(),
        "{checked:?}"
    );
    fixture
}

pub(super) fn assert_canonical_runtime_success(
    source: &str,
    limits: &[(&str, &str)],
    expected: &str,
) {
    let fixture = canonical_admitted(source);
    canonical_execution_matrix(&fixture, limits, |out| {
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, expected.as_bytes());
    });
}

pub(super) fn assert_canonical_runtime_fault(
    source: &str,
    limits: &[(&str, &str)],
    stdout_before_fault: &[u8],
    diagnostic: &str,
) {
    let fixture = canonical_admitted(source);
    canonical_execution_matrix(&fixture, limits, |out| {
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{stderr}");
        assert_eq!(out.stdout, stdout_before_fault, "{stderr}");
        assert!(
            stderr.contains("R0001") && stderr.contains(diagnostic),
            "expected {diagnostic:?}: {stderr}"
        );
    });
}

pub(super) fn rejects(source: &str, words: &[&str]) {
    rejects_case(Fixture::new(source), source, words);
}

pub(super) fn rejects_canonical(source: &str, words: &[&str]) {
    rejects_case(Fixture::canonical(source), source, words);
}

fn rejects_case(fixture: Fixture, source: &str, words: &[&str]) {
    let source_error = fixture
        .directory
        .get()
        .is_none()
        .then(|| crate::support::semantic::source_rejection(source));
    let diagnostic = match source_error.flatten() {
        Some(error) => error.diagnostic("main.flx", source),
        None => {
            let out = fixture.cli("check", "");
            assert!(!out.status.success() && out.stdout.is_empty(), "{source}");
            String::from_utf8(out.stderr).expect("UTF-8 CLI diagnostic")
        }
    };
    assert!(
        words.iter().all(|word| diagnostic.contains(word)),
        "expected {words:?}: {diagnostic}\nsource fixture:\n{source}"
    );
}

/// Ordinary semantic equivalence retains both optimizer policies in process.
pub(super) fn accepts_with_policies(source: &str, expected: &str) {
    crate::support::semantic::equivalent(
        source,
        crate::support::semantic::Outcome::Ok(expected),
        &[],
    );
}
