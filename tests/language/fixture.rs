use crate::support::{configure_execution, piped_output, script_command, TempDir};
use std::{path::Path, process::Output};

pub(super) struct Fixture(TempDir, bool);

impl Fixture {
    pub(super) fn new(source: &str) -> Self {
        Self(
            TempDir::with_script("flux-language", "main.flx", source),
            false,
        )
    }

    pub(super) fn canonical(source: &str) -> Self {
        let mut fixture = Self::new(source);
        fixture.1 = true;
        fixture
    }

    pub(super) fn path(&self) -> &Path {
        self.0.path()
    }

    pub(super) fn write(&self, filename: &str, source: &str) {
        self.0.write(filename, source);
    }

    pub(super) fn cli(&self, mode: &str, input: &str) -> Output {
        piped_output(
            &mut script_command(
                self.path(),
                self.1
                    .then_some("--canonical-syntax")
                    .into_iter()
                    .chain(Some(mode).filter(|mode| !mode.is_empty())),
                "main.flx",
            ),
            input.as_bytes(),
        )
    }

    pub(super) fn accepts(&self, input: &str, expected: &str) {
        self.accepts_in_modes(input, expected, &["check", "hir", "run-hir", ""]);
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

/// Check and execute a canonical standalone script through both CLI runners.
pub(super) fn accepts_canonical_script(source: &str, expected: &str) {
    Fixture::canonical(source).accepts_in_modes("", expected, &["check", "run-hir", ""]);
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
                ["--canonical-syntax"]
                    .into_iter()
                    .chain(Some(mode).filter(|mode| !mode.is_empty())),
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
    let out = fixture.cli("check", "");
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && out.stdout.is_empty(), "{source}");
    assert!(
        words.iter().all(|word| error.contains(word)),
        "expected {words:?}: {error}"
    );
}
