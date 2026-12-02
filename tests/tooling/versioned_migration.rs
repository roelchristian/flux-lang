use crate::support::{canonical_flux, TempDir};
use flux_lang::LANGUAGE_DRAFT;
use serde_json::Value;
use std::{fs, path::Path, process::Output};

fn migrate(dir: &Path, from: &str, to: &str, graph: bool) -> Output {
    let mut command = canonical_flux();
    command
        .current_dir(dir)
        .args(["migrate", "--from", from, "--to", to]);
    if graph {
        command.arg("--graph");
    }
    command.arg("root.flx").output().unwrap()
}

fn stdout(o: Output) -> String {
    assert!(
        o.status.success() && o.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap()
}

fn rejected(o: Output, reason: &str) {
    assert!(!o.status.success() && o.stdout.is_empty(), "{o:?}");
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains(reason), "{stderr}");
}

#[test]
fn forward_root_keeps_textus_boundaries_comments_and_crlf_without_running() {
    let source = concat!(
        "-- #\"comment\"\r\n",
        "length := #\"café\"\r\n",
        "adjacent := [\"\"\"a\"]\r\n",
        "!^ =>\r\n",
        "    ! print (length, # adjacent)\r\n",
    );
    let dir = TempDir::with_script("versioned-root", "root.flx", source);
    let migrated = stdout(migrate(dir.path(), "0.51", LANGUAGE_DRAFT, false));
    assert_eq!(
        migrated,
        source
            .replace("#\"café\"", "# \"café\"")
            .replace("[\"\"\"", "[\"\" \"")
    );
    assert_eq!(fs::read_to_string(dir.join("root.flx")).unwrap(), source);
    dir.write("checked.flx", migrated);
    let run = canonical_flux()
        .current_dir(dir.path())
        .args(["run-hir", "checked.flx"])
        .output()
        .unwrap();
    assert_eq!(stdout(run).replace("\r\n", "\n"), "(4, 2)\n");
}

#[test]
fn graph_deduplicates_aliases_preserves_original_path_ids_and_emits_changed_files_only() {
    let root = "<< \"./deps/library.flx\" : left\n<< \"./deps/library.flx\" : right\n!^ =>\n    ! print (left.answer, right.answer)\n";
    let source = "answer : z^s := ^ =>\n    @[ ^: \"stop\"] 9z\n>> (answer)\n";
    let dir = TempDir::with_script("versioned-graph", "root.flx", root);
    let link = dir.write("deps/library.flx", source);
    rejected(
        migrate(dir.path(), "0.47", "current", false),
        "imported source needs migration; use --graph",
    );
    let first = stdout(migrate(dir.path(), "0.47", "current", true));
    let second = stdout(migrate(dir.path(), "0.47", "current", true));
    assert_eq!(first, second);
    let graph: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(graph["from"], "0.47");
    assert_eq!(graph["to"], LANGUAGE_DRAFT);
    assert_eq!(
        graph["root"],
        dir.join("root.flx")
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
    );
    let files = graph["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(
        files[0]["path"],
        link.canonicalize().unwrap().to_str().unwrap()
    );
    assert_eq!(files[0]["source"], source.replace("@[ ^:", "@ [ ^:"));
    assert_eq!(fs::read_to_string(&link).unwrap(), source);
    assert_eq!(fs::read_to_string(dir.join("root.flx")).unwrap(), root);
    dir.write("deps/library.flx", files[0]["source"].as_str().unwrap());
    let run = canonical_flux()
        .current_dir(dir.path())
        .arg("root.flx")
        .output()
        .unwrap();
    assert_eq!(stdout(run).replace("\r\n", "\n"), "(err stop, err stop)\n");
}

#[test]
fn canonical_overlay_is_idempotent_and_does_not_guess_versions_or_execute_actions() {
    let source = "pending := print \"not executed\"\n";
    let dir = TempDir::with_script("versioned-unchanged", "root.flx", source);
    assert_eq!(
        stdout(migrate(dir.path(), "current", "current", false)),
        source
    );
    let graph: Value =
        serde_json::from_str(&stdout(migrate(dir.path(), "0.85", "current", true))).unwrap();
    assert_eq!(graph["files"], serde_json::json!([]));
    for version in ["0.39", "0.79", "0.84", "0.999", "0.+1"] {
        rejected(
            migrate(dir.path(), version, "current", true),
            "unsupported migration source",
        );
    }
    rejected(
        migrate(dir.path(), "current", "0.52", false),
        "migration target must be current",
    );
    assert_eq!(fs::read_to_string(dir.join("root.flx")).unwrap(), source);
}

#[test]
fn pre_brevitas_preserves_selector_order_and_pre_morphology_preserves_grouped_reduction() {
    let source = "outer ::\n    inner : z\nroot_type ::\n    outer : outer\npoint := root_type {outer := outer {inner := 9z}}\nanswer := .inner.outer point\n!^ =>\n    ! print answer\n";
    let dir = TempDir::with_script("versioned-selectors", "root.flx", source);
    let converted = stdout(migrate(dir.path(), "0.71", "current", false));
    assert_eq!(converted, source.replace(".inner.outer", ".inner .outer"));
    let source = "amounts := [1z 2z]\nsum := +/(amounts)\n!^ =>\n    ! print sum\n";
    dir.write("root.flx", source);
    let converted = stdout(migrate(dir.path(), "0.77", "current", false));
    assert_eq!(converted, source.replace("+/(", "+/ ("));
}

#[test]
fn forward_concordia_rewrites_root_and_imported_offside_scopes() {
    let root = "<< \"./dep.flx\" : dep;\n!^{ ! print dep.answer; };\n";
    let source = "answer : z := { x := 8z; + x 1z };\n>> (answer);\n";
    let dir = TempDir::with_script("versioned-concordia", "root.flx", root);
    dir.write("dep.flx", source);
    let graph: Value =
        serde_json::from_str(&stdout(migrate(dir.path(), "0.40", "current", true))).unwrap();
    let files = graph["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    for file in files {
        let path = Path::new(file["path"].as_str().unwrap());
        assert!(!file["source"].as_str().unwrap().contains(";"), "{file}");
        if path.ends_with("root.flx") {
            assert_eq!(fs::read_to_string(path).unwrap(), root);
            dir.write("root.flx", file["source"].as_str().unwrap());
        } else {
            assert!(path.ends_with("dep.flx"));
            assert_eq!(fs::read_to_string(path).unwrap(), source);
            dir.write("dep.flx", file["source"].as_str().unwrap());
        }
    }
    let run = canonical_flux()
        .current_dir(dir.path())
        .arg("root.flx")
        .output()
        .unwrap();
    assert_eq!(stdout(run).replace("\r\n", "\n"), "9\n");
}

#[test]
fn pre_brevitas_071_keeps_comprehension_semicolons() {
    let source = "squares := [* . . ; [2z 3z]]\n";
    let dir = TempDir::with_script("versioned-comprehension", "root.flx", source);
    assert_eq!(
        stdout(migrate(dir.path(), "0.71", "current", false)),
        source
    );
}

#[test]
fn migration_separates_legacy_tacit_distinct_but_not_current_qualifiers() {
    let legacy = concat!(
        "singleton : .{id:z} -> [z] => =.[.id]\n",
        "qualified : [.{id:z}] -> [.{id:z}] => =.[.id] .\n",
        "!^ =>\n",
        "    ! print singleton .{id := 42z}\n",
    );
    let dir = TempDir::with_script("versioned-key-boundary", "root.flx", legacy);
    for draft in ["0.85", "0.86"] {
        let revised = stdout(migrate(dir.path(), draft, "current", false));
        assert_eq!(revised, legacy.replacen("=.[.id]", "=. [.id]", 1));
        assert_eq!(fs::read_to_string(dir.join("root.flx")).unwrap(), legacy);
        dir.write("checked.flx", revised);
        let run = canonical_flux()
            .current_dir(dir.path())
            .arg("checked.flx")
            .output()
            .unwrap();
        assert_eq!(stdout(run).replace("\r\n", "\n"), "[42]\n");
    }
    let current = "unique : [.{id:z}] -> [.{id:z}] => =.[.id]\n";
    dir.write("root.flx", current);
    assert_eq!(
        stdout(migrate(dir.path(), "current", "current", false)),
        current
    );
}

#[test]
fn pre_comment_migration_preserves_adjacent_signed_block_results() {
    let source = concat!(
        "-- An old brace-minus sequence is computational syntax: {-\n",
        "value := {-1z};\n",
        "!^{ ! print (value,\"{- literal -}\"); };\n",
    );
    let dir = TempDir::with_script("versioned-comment-boundary", "root.flx", source);
    let converted = stdout(migrate(dir.path(), "0.40", "current", false));
    assert!(converted.contains("-- An old brace-minus sequence is computational syntax: {-"));
    assert!(converted.contains("\"{- literal -}\""));
    assert_eq!(fs::read_to_string(dir.join("root.flx")).unwrap(), source);
    dir.write("checked.flx", converted);
    let run = canonical_flux()
        .current_dir(dir.path())
        .arg("checked.flx")
        .output()
        .unwrap();
    assert_eq!(stdout(run), "(-1, {- literal -})\n");
}
