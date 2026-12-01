// Each integration test target compiles this module independently.
#![allow(dead_code)]

use std::{
    ffi::OsStr,
    fs,
    io::{ErrorKind, Write},
    ops::Deref,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

/// Parse a fixture whose authored syntax intentionally uses compatibility forms.
pub fn parse_historical(source: &str) -> Result<flux_lang::parser::Program, flux_lang::Error> {
    flux_lang::parser::parse_with_syntax(source, flux_lang::SyntaxPolicy::Historical)
}

/// Format a compatibility fixture without silently migrating its syntax.
pub fn format_historical(source: &str) -> Result<String, flux_lang::Error> {
    flux_lang::format_source_with_syntax(source, flux_lang::SyntaxPolicy::Historical)
}

/// Existing regression fixtures intentionally exercise historical source.
pub fn flux() -> Command {
    let mut command = canonical_flux();
    command.env("FLUX_HISTORICAL_SYNTAX", "1");
    command
}

/// Do not let the caller's shell weaken the canonical corpus gate.
pub fn canonical_flux() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flux"));
    command.env_remove("FLUX_HISTORICAL_SYNTAX");
    command
}

/// Keep the calling fixture in control of cwd, path spelling and mode order.
pub fn script_command(
    directory: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    script: impl AsRef<Path>,
) -> Command {
    let mut command = flux();
    command
        .current_dir(directory)
        .args(args)
        .arg(script.as_ref());
    command
}

pub fn script_output(
    directory: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    script: impl AsRef<Path>,
) -> Output {
    script_command(directory, args, script)
        .output()
        .expect("invoke Flux CLI")
}

/// Check admission, HIR introspection, and both CLI execution routes.
pub fn assert_historical_script(f: &TempDir, from: &str, path: &str, expected: &str) {
    for cmd in ["check", "hir", "run-hir", ""] {
        let out = script_output(
            &f.join(from),
            Some(cmd).filter(|mode| !mode.is_empty()),
            path,
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{cmd} {path}: {stderr}");
        match cmd {
            "check" => assert!(stdout.is_empty(), "check executed effects"),
            "hir" => assert!(stdout.contains("HirProgram"), "missing typed HIR"),
            _ => assert_eq!(stdout, expected, "{cmd} {path}"),
        }
    }
}

pub fn reject_historical_script(f: &TempDir, path: &str, fragments: &[&str]) -> String {
    let mut primary = String::new();
    for cmd in ["check", "run-hir", ""] {
        let out = script_output(f.path(), Some(cmd).filter(|mode| !mode.is_empty()), path);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{cmd}: {out:?}"
        );
        assert!(
            fragments.iter().all(|part| stderr.contains(part)),
            "{cmd}: expected {fragments:?}, got {stderr}",
        );
        if cmd == "check" {
            primary = stderr.into_owned();
        }
    }
    primary
}

/// Run a finite stdin transcript and close the pipe before waiting for EOF.
pub fn piped_output(command: &mut Command, input: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("invoke Flux CLI");
    child
        .stdin
        .take()
        .expect("Flux stdin")
        .write_all(input)
        .expect("write Flux stdin");
    child.wait_with_output().expect("wait for Flux output")
}

pub fn configure_execution(command: &mut Command, generic: bool, limits: &[(&str, &str)]) {
    for variable in [
        "FLUX_OPTIMIZE",
        "FLUX_MAX_ELEMENTS",
        "FLUX_MAX_MEMORY",
        "FLUX_MAX_WORK",
        "FLUX_MAX_RANK",
        "FLUX_MAX_EXACT_BITS",
        "FLUX_MAX_NUMERIC_ITERATIONS",
        "FLUX_MAX_DEPTH",
        "FLUX_MAX_FRAMES",
        "FLUX_MAX_INPUT_BYTES",
        "FLUX_MAX_OUTPUT_BYTES",
    ] {
        command.env_remove(variable);
    }
    if generic {
        command.env("FLUX_OPTIMIZE", "0");
    }
    command.envs(limits.iter().copied());
}

/// Give each fixture a private directory, even across concurrent test binaries.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(prefix: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir();
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!("{prefix}-{}-{n}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test directory {}: {error}", path.display()),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn with_script(prefix: &str, filename: &str, source: &str) -> Self {
        let dir = Self::new(prefix);
        dir.write(filename, source);
        dir
    }

    pub fn write(&self, filename: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.join(filename);
        fs::create_dir_all(path.parent().expect("fixture file has a directory"))
            .expect("create fixture directory");
        fs::write(&path, contents).expect("write fixture file");
        path
    }
}

impl Deref for TempDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        self.path()
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        self.path()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
