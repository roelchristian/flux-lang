use crate::support::{piped_output, script_command, TempDir};
use std::{path::Path, process::Output};

pub(super) struct Fixture(TempDir);

impl Fixture {
    pub(super) fn new(source: &str) -> Self {
        Self(TempDir::with_script("flux-language", "main.flx", source))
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
                Some(mode).filter(|mode| !mode.is_empty()),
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
    let out = Fixture::new(source).cli("check", "");
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && out.stdout.is_empty(), "{source}");
    assert!(
        words.iter().all(|word| error.contains(word)),
        "expected {words:?}: {error}"
    );
}
