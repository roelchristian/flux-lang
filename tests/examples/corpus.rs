use crate::support::{canonical_flux as flux, piped_output, TempDir};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
    process::Output,
};

fn relative(path: &str) -> &Path {
    let path = Path::new(path);
    assert!(
        !path.as_os_str().is_empty()
            && path
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
        "manifest paths must remain within the fixture tree: {path:?}"
    );
    path
}

fn walk(dir: &Path, visit: &mut impl FnMut(&Path, bool)) {
    for file in fs::read_dir(dir).unwrap() {
        let file = file.unwrap();
        let path = file.path();
        let ty = file.file_type().unwrap();
        assert!(!ty.is_symlink(), "symlink in example corpus: {path:?}");
        visit(&path, ty.is_dir());
        if ty.is_dir() {
            walk(&path, visit);
        }
    }
}

// Capture directories as well as file contents so reused read-only fixtures
// cannot accidentally carry an unexpected empty directory to the next run.
type Tree = BTreeMap<PathBuf, Option<Vec<u8>>>;

fn snapshot(dir: &Path) -> Tree {
    let mut tree = BTreeMap::new();
    walk(dir, &mut |path, is_dir| {
        tree.insert(
            path.strip_prefix(dir).unwrap().into(),
            (!is_dir).then(|| fs::read(path).unwrap()),
        );
    });
    tree
}

fn stage(tree: &Tree) -> TempDir {
    let dir = TempDir::new("corpus");
    for (path, bytes) in tree {
        let dest = dir.join(path);
        if let Some(bytes) = bytes {
            fs::write(dest, bytes).unwrap();
        } else {
            fs::create_dir(dest).unwrap();
        }
    }
    dir
}

fn verify_files(dir: &Path, expected: &Tree, context: &str) {
    let actual = snapshot(dir);
    let changed: BTreeSet<_> = actual
        .keys()
        .chain(expected.keys())
        .filter(|file| actual.get(*file) != expected.get(*file))
        .collect();
    assert!(
        changed.is_empty(),
        "{context}: unexpected changes to {changed:?}"
    );
}

fn run(dir: &Path, spec: &Value, mode: &str, optimize: bool) -> Output {
    let mut cmd = flux();
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("FLUX_")
        {
            cmd.env_remove(key);
        }
    }
    cmd.current_dir(dir.join(relative(spec["cwd"].as_str().unwrap_or("."))));
    if !mode.is_empty() {
        cmd.arg(mode);
    }
    cmd.arg(dir.join(relative(spec["entry"].as_str().unwrap())));
    if mode == "check" {
        return cmd.output().unwrap();
    }
    cmd.env("FLUX_OPTIMIZE", if optimize { "1" } else { "0" });
    if let Some(args) = spec["args"].as_array().filter(|args| !args.is_empty()) {
        cmd.arg("--")
            .args(args.iter().map(|arg| arg.as_str().unwrap()));
    }
    piped_output(&mut cmd, spec["stdin"].as_str().unwrap_or("").as_bytes())
}

fn verify(output: &Output, expected: &Value, context: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        output.status.code().map(i64::from),
        Some(expected["status"].as_i64().unwrap_or(0)),
        "{context}: {stderr}"
    );
    if let Some(expected) = expected["stdout"].as_str() {
        assert_eq!(stdout.replace("\r\n", "\n"), expected, "{context}");
    }
    if let Some(fragment) = expected["stderr_contains"].as_str() {
        assert!(
            stderr.contains(fragment),
            "{context}: wanted {fragment:?}, got {stderr:?}"
        );
    } else {
        assert!(stderr.is_empty(), "{context}: {stderr}");
    }
}

#[test]
fn every_public_example_checks_and_runs_with_its_manifest_contract() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest: Vec<Value> =
        serde_json::from_str(include_str!("../../examples/manifest.json")).unwrap();
    let mut all = BTreeSet::new();
    walk(&repo.join("examples"), &mut |path, _| {
        if path.extension().is_some_and(|e| e == "flx") {
            all.insert(path.canonicalize().unwrap());
        }
    });
    // Include library-only modules as well as executable entry points.
    // All tracked Flux source uses LF, including Windows checkouts.
    for path in &all {
        let source = fs::read_to_string(path).unwrap();
        let lines: Vec<_> = source.lines().collect();
        let standalone_comment = |line: &str| line.trim_start().starts_with("--");
        for (i, pair) in lines.windows(2).enumerate() {
            if standalone_comment(pair[0]) != standalone_comment(pair[1]) {
                assert!(
                    pair.iter().any(|line| line.trim().is_empty()),
                    "{path:?}: expected a blank line between lines {} and {} around a comment block",
                    i + 1,
                    i + 2
                );
            }
        }
        let out = flux().args(["fmt", "--check"]).arg(path).output().unwrap();
        assert!(
            out.status.success() && out.stdout.is_empty() && out.stderr.is_empty(),
            "noncanonical example {path:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let mut covered = BTreeSet::new();
    let mut entries = BTreeSet::new();
    let initial = snapshot(&repo.join("examples"));
    let initial: Tree = std::iter::once((PathBuf::from("examples"), None))
        .chain(
            initial
                .into_iter()
                .map(|(path, node)| (Path::new("examples").join(path), node)),
        )
        .collect();
    let readonly = stage(&initial);
    for spec in manifest {
        let entry = relative(spec["entry"].as_str().unwrap());
        assert!(entry.starts_with("examples") && entries.insert(entry.to_owned()));
        assert!(
            spec["stdout"].is_string(),
            "missing expected stdout: {entry:?}"
        );
        let graph = flux_lang::modules::load_with_syntax(
            repo.join(entry),
            flux_lang::parser::SyntaxPolicy::Canonical,
        )
        .unwrap_or_else(|e| panic!("{}", e.diagnostic()));
        assert!(
            graph.program.entry.is_some(),
            "library listed as executable: {entry:?}"
        );
        covered.extend(
            graph
                .sources
                .files()
                .iter()
                .map(|f| f.path.canonicalize().unwrap()),
        );

        // Checking does not read runtime optimization options and must not execute writes.
        let context = format!("{entry:?} [check]");
        verify(
            &run(readonly.path(), &spec, "check", false),
            &serde_json::json!({"stdout": ""}),
            &context,
        );
        verify_files(readonly.path(), &initial, &context);

        let files = spec["files"].as_object();
        for (mode, optimize) in [
            ("", true),
            ("run-hir", true),
            ("", false),
            ("run-hir", false),
        ] {
            // Writers need a clean output path on each first run. A non-writer
            // reuses the shared copy, which is verified after each invocation.
            let writable = files.map(|_| stage(&initial));
            let dir = writable.as_ref().unwrap_or(&readonly).path();
            let context = format!(
                "{entry:?} [{}, optimized={optimize}]",
                if mode.is_empty() {
                    "ordinary CLI"
                } else {
                    mode
                },
            );
            verify(&run(dir, &spec, mode, optimize), &spec, &context);
            let mut written = None;
            if let Some(files) = files {
                let expected_files = written.insert(initial.clone());
                let cwd = relative(spec["cwd"].as_str().unwrap_or("."));
                for (name, expected) in files {
                    let expected =
                        fs::read(repo.join(relative(expected.as_str().unwrap()))).unwrap();
                    let generated = cwd.join(relative(name));
                    let bytes = fs::read(dir.join(&generated)).unwrap();
                    let canonical =
                        |bytes: &[u8]| std::str::from_utf8(bytes).unwrap().replace("\r\n", "\n");
                    assert_eq!(canonical(&bytes), canonical(&expected), "{context}: {name}");
                    let generated: PathBuf = generated
                        .components()
                        .filter_map(|c| match c {
                            Component::Normal(part) => Some(part),
                            _ => None,
                        })
                        .collect();
                    for parent in generated
                        .ancestors()
                        .skip(1)
                        .filter(|p| !p.as_os_str().is_empty())
                    {
                        expected_files.entry(parent.into()).or_insert(None);
                    }
                    assert!(expected_files.insert(generated, Some(bytes)).is_none());
                }
            }
            let expected = written.as_ref().unwrap_or(&initial);
            verify_files(dir, expected, &context);
            if let Some(rerun) = spec.get("rerun") {
                verify(&run(dir, &spec, mode, optimize), rerun, &context);
                verify_files(dir, expected, &context);
            }
        }
    }
    assert_eq!(
        covered, all,
        "unverified executable or unreferenced library"
    );
}

#[test]
fn calibration_checks_shape_statically_and_runtime_inputs_before_output() {
    let source = include_str!("../../examples/applications/exact-analytics/analytics.flx");
    let readings = include_str!("../../examples/applications/exact-analytics/measurements.csv");
    let references = include_str!("../../examples/applications/exact-analytics/references.csv");
    let absent = TempDir::with_script("calibration-static", "analytics.flx", source);
    let run = |fixture: &TempDir, mode: &str, entry: &str| {
        let mut command = flux();
        crate::support::configure_execution(&mut command, false, &[]);
        command
            .current_dir(fixture.path())
            .args([mode, entry])
            .output()
            .unwrap()
    };
    verify(
        &run(&absent, "check", "analytics.flx"),
        &serde_json::json!({"stdout": ""}),
        "checking requires no CSV",
    );
    let wrong_shape = source.replace("totals : [|d | 2]", "totals : [|d | 3]");
    assert_ne!(wrong_shape, source);
    absent.write("wrong.flx", wrong_shape);
    let rejected = run(&absent, "check", "wrong.flx");
    assert_eq!(rejected.status.code(), Some(1));
    assert!(rejected.stdout.is_empty());
    let error = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        error.contains("shape") && !error.contains("analytics_err: input"),
        "{error}"
    );
    assert!(!absent.join("findings.csv").exists());

    let verify_rejection = |fixture: &TempDir, case: &str, diagnostic: &str| {
        let out = run(fixture, "run-hir", "analytics.flx");
        assert_eq!(out.status.code(), Some(1), "{case}");
        assert!(out.stdout.is_empty(), "{case}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("R0101") && stderr.contains(diagnostic),
            "{case}: {stderr}"
        );
        assert!(!fixture.join("findings.csv").exists(), "{case}");
    };
    let input = "analytics_err: input ";
    let grid = "grid expected one reading per sensor and period";
    verify_rejection(&absent, "missing runtime files", input);
    let fixture = TempDir::with_script("calibration-rejection", "analytics.flx", source);
    fixture.write("references.csv", references);
    for (case, readings, diagnostic) in [
        (
            "missing coordinate replaced by duplicate",
            readings.replace("A,1,10.25", "A,2,10.25"),
            grid,
        ),
        (
            "unmatched input hidden by inner join",
            format!("{readings}C,1,1.00\n"),
            grid,
        ),
        (
            "malformed typed decimal",
            readings.replace("21.00", "broken"),
            input,
        ),
    ] {
        fixture.write("measurements.csv", readings);
        verify_rejection(&fixture, case, diagnostic);
    }
}
