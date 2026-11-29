use crate::support::{piped_output, script_command, TempDir};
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
        for mode in ["check", "hir", "run-hir", ""] {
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
