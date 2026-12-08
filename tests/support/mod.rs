// Each integration test target compiles this module independently.
#![allow(dead_code)]

pub mod ordered_traversal;
pub mod semantic;

use std::{
    ffi::OsStr,
    fs,
    io::{ErrorKind, Write},
    ops::Deref,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

/// Do not let the caller's shell weaken the canonical corpus gate.
pub fn flux() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flux"));
    command.env_remove("FLUX_HISTORICAL_SYNTAX");
    command.env_remove("FLUX_EXECUTION_METRICS");
    command.env_remove("FLUX_TRANSITUS_PHASE_DETAIL");
    command.env_remove("FLUX_BACKEND_AUDIT");
    command.env_remove("FLUX_BACKEND_AUDIT_REFERENCE");
    command.env_remove("FLUX_REGISTRUM");
    command.env_remove("FLUX_BACKEND");
    command
}

pub fn canonical_flux() -> Command {
    flux()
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

#[track_caller]
pub fn phase_count(output: &Output, name: &str) -> usize {
    let report = std::str::from_utf8(&output.stderr).expect("phase report is UTF-8");
    let value = report
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .find_map(|(key, value)| (key == name).then_some(value))
        .unwrap_or_else(|| panic!("missing counter {name} in {output:?}"));
    value
        .parse()
        .unwrap_or_else(|error| panic!("invalid counter {name}={value:?}: {error}"))
}

/// Check admission, HIR introspection, and both CLI execution routes.
pub fn assert_script(f: &TempDir, from: &str, path: &str, expected: &str) {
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

pub fn reject_script(f: &TempDir, path: &str, fragments: &[&str]) -> String {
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

/// Match the ordinary CLI optimizer policy for in-process semantic witnesses.
/// Resource and host-policy contracts use explicit options in their own tests;
/// only this scheduled optimized/generic selector is inherited here.
pub fn semantic_options() -> flux_lang::RuntimeOptions {
    flux_lang::RuntimeOptions {
        optimize: match std::env::var("FLUX_OPTIMIZE") {
            Ok(value) => match value.as_str() {
                "0" => false,
                "1" => true,
                _ => panic!("FLUX_OPTIMIZE must be 0 or 1"),
            },
            Err(std::env::VarError::NotPresent) => true,
            Err(std::env::VarError::NotUnicode(_)) => panic!("FLUX_OPTIMIZE must be 0 or 1"),
        },
        ..Default::default()
    }
}

/// Provide an explicit stack for deep source fixtures without changing libtest's
/// process-wide defaults. Deep authored call/application fixtures still exercise
/// their full contract when moved out of a subprocess.
pub fn with_semantic_stack<T: Send>(run: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("flux-semantic-fixture".to_owned())
            .stack_size(8 * 1024 * 1024)
            .spawn_scoped(scope, run)
            .expect("start semantic fixture worker");
        match worker.join() {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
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
