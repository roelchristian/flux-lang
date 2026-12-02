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

#[test]
fn applicatio_migration_groups_old_computed_callees_and_preserves_bound_values() {
    let source = concat!(
        "{- 0.87 admits multiline comments. -}\n",
        "make(x: z): z -> z := \\ y -> + x y\n",
        "add/2 : z -> z -> z => +\n",
        "holder ::\n",
        "    handler : z -> z\n",
        "f := make 4z\n",
        "obj := holder {handler := f}\n",
        "one := @ make 4z 6z\n",
        "two := @ .handler obj 9z\n",
        "three := @@ &add (2z, 3z)\n",
        "four := @ f 2z\n",
        "!^ =>\n",
        "    ! print (one, two, three, four)\n",
    );
    let dir = TempDir::with_script("versioned-applicatio", "root.flx", source);
    let migrated = stdout(migrate(dir.path(), "0.87", "current", false));
    assert_eq!(
        migrated,
        source
            .replace("@ make 4z 6z", "@ (make 4z) 6z")
            .replace("@ .handler obj 9z", "@ (.handler obj) 9z")
    );
    assert_eq!(fs::read_to_string(dir.join("root.flx")).unwrap(), source);
    dir.write("checked.flx", migrated);
    assert_eq!(
        stdout(
            canonical_flux()
                .current_dir(dir.path())
                .args(["run-hir", "checked.flx"])
                .output()
                .unwrap()
        ),
        "(10, 13, 5, 6)\n"
    );
}

#[test]
fn applicatio_reifies_plain_callees_but_preserves_lexical_shadowing() {
    let source = concat!(
        "add/2 : z -> z -> z => +\n",
        "inc(x: z): z := + x 1z\n",
        "local(inc: z -> z): z := @ inc 9z\n",
        "!^ =>\n",
        "    ! print (@ inc 4z, @@ add (2z, 3z), @ .amount .{amount := 5z}, local &(* _ 2z))\n",
    );
    let dir = TempDir::with_script("applicatio-reification", "root.flx", source);
    assert_eq!(
        stdout(
            canonical_flux()
                .current_dir(dir.path())
                .args(["run-hir", "root.flx"])
                .output()
                .unwrap()
        ),
        "(5, 5, 5, 18)\n"
    );
}

#[test]
fn applicatio_migration_preserves_imported_callback_markers_and_groups_nested_callees() {
    let root = concat!(
        "<< \"./library.flx\" : left\n",
        "<< \"./library.flx\" : right\n",
        "inc(x: z): z := + x 1z\n",
        "!^ =>\n",
        "    ! print (left.calc inc 2z, right.calc inc 4z)\n",
    );
    let library = concat!(
        "make_pair(x: z): z -> z -> z := \\ y -> \\ v -> + x (+ y v)\n",
        "calc(f/1: z -> z, x: z): z := @ f (@ @ make_pair x 3z 4z)\n",
        ">> calc\n",
    );
    let dir = TempDir::with_script("versioned-applicatio-graph", "root.flx", root);
    dir.write("library.flx", library);
    let graph: Value =
        serde_json::from_str(&stdout(migrate(dir.path(), "0.87", "current", true))).unwrap();
    let files = graph["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(
        files[0]["source"],
        library.replace("@ @ make_pair x 3z 4z", "@ (@ (make_pair x) 3z) 4z")
    );
    assert_eq!(
        fs::read_to_string(dir.join("library.flx")).unwrap(),
        library
    );
    dir.write("library.flx", files[0]["source"].as_str().unwrap());
    assert_eq!(
        stdout(
            canonical_flux()
                .current_dir(dir.path())
                .args(["run-hir", "root.flx"])
                .output()
                .unwrap()
        ),
        "(10, 12)\n"
    );
}

#[test]
fn applicatio_migration_separates_new_derivatives_from_older_prefix_operands() {
    let source = concat!(
        "sum_add(xs: [z], k: z): z := + (+/ xs) k\n",
        "double(x: z): z := * x 2z\n",
        "total := sum_add@: double [1z 2z] 3z -- keep sum_add@:\n",
        "literal := \"sum_add@:\"\n",
        "!^ =>\n",
        "    ! print (total, literal)\n",
    );
    let dir = TempDir::with_script("versioned-applicatio-boundary", "root.flx", source);
    let migrated = stdout(migrate(dir.path(), "0.87", "current", false));
    assert_eq!(
        migrated,
        source.replace("sum_add@: double", "sum_add @: double")
    );
    dir.write("checked.flx", migrated);
    assert_eq!(
        stdout(
            canonical_flux()
                .current_dir(dir.path())
                .args(["run-hir", "checked.flx"])
                .output()
                .unwrap()
        ),
        "(9, sum_add@:)\n"
    );
}

#[test]
fn derivation_migration_preserves_independent_seeded_operator_boundaries() {
    let old = "twice(x:z):z := + x x\n!^ =>\n    ! print twice/: + 0z [1z 2z]\n";
    let dir = TempDir::with_script("seeded-boundary", "root.flx", old);
    let migrated = stdout(migrate(dir.path(), "0.87", "current", false));
    assert_eq!(migrated, old.replace("twice/:", "twice /:"));
    dir.write("converted.flx", migrated);
    let run = canonical_flux()
        .current_dir(dir.path())
        .args(["run-hir", "converted.flx"])
        .output()
        .unwrap();
    assert_eq!(stdout(run), "6\n");
}

#[test]
fn earlier_computed_shape_operand_does_not_become_a_literal_qualifier() {
    let original = "n := 2n\nmatrix := #*[n] [4z 5z]\n";
    let dir = TempDir::with_script("versioned-mensura-shape", "root.flx", original);
    for version in ["0.85", "0.87"] {
        assert_eq!(
            stdout(migrate(dir.path(), version, "current", false)),
            original.replace("#*[", "#* [")
        );
    }
}

#[test]
fn effectus_migration_preserves_adjacent_projection_and_conditional() {
    let dir = TempDir::new("effectus-projection-boundary");
    let source = concat!(
        "row := .{valid := 1b}\n",
        "left := .{value := 7z}\n",
        "right := .{value := 9z}\n",
        "selected := .value?.valid row left right\n",
        "!^ =>\n",
        "    ! print selected\n",
    );
    fs::write(dir.path().join("root.flx"), source).unwrap();
    let migrated = stdout(migrate(dir.path(), "0.87", "current", false));
    assert!(migrated.contains(".value ?.valid"), "{migrated}");
    assert_eq!(
        fs::read_to_string(dir.path().join("root.flx")).unwrap(),
        source
    );
    fs::write(dir.path().join("root.flx"), migrated).unwrap();
    let actual = stdout(
        canonical_flux()
            .current_dir(dir.path())
            .args(["run-hir", "root.flx"])
            .output()
            .unwrap(),
    );
    assert_eq!(actual, "7\n");
}

#[test]
fn conversio_migration_separates_old_empty_operands_only() {
    let old = r#"-- Delimiter in a comment :[]
tag := ":[]"
empty:[z] := [+ x 1z ; x:[]]
text := $"count {# [+ x 1z ; x:[]]}"
f(x:?z):[z] := ?= x =>
    ?0 :[]
    ?1 n : [n]
!^ =>
    ! print (empty, f ?0, tag, text)
"#;
    let dir = TempDir::with_script("conversio-boundary", "root.flx", old);
    let new = stdout(migrate(dir.path(), "0.87", "current", false));
    assert_eq!(
        new,
        old.replace("x:[]", "x: []").replace("?0 :[]", "?0 : []"),
    );
    assert_eq!(fs::read_to_string(dir.join("root.flx")).unwrap(), old);
    dir.write("checked.flx", new);
    let run = canonical_flux()
        .current_dir(dir.path())
        .args(["run-hir", "checked.flx"])
        .output()
        .unwrap();
    assert_eq!(
        stdout(run).replace("\r\n", "\n"),
        "([], [], :[], count 0)\n"
    );
}

#[test]
fn concordia_iv_reader_composes_applicatio_and_conversio_edits() {
    let old = r#"{- Do not rewrite @ or :[] in a comment. -}
make(x:z): z -> z := \ y -> + x y
computed := @ make 4z 6z
empty:[z] := [+ x 1z ; x:[]]
text := $"count {# [+ x 1z ; x:[]]}"
!^ =>
    ! print (computed, empty, text)
"#;
    let dir = TempDir::with_script("pre-applicatio-conversio", "root.flx", old);
    let new = stdout(migrate(dir.path(), "0.87", "current", false));
    assert_eq!(
        new,
        old.replace("@ make 4z", "@ (make 4z)")
            .replace("x:[]", "x: []")
    );
    assert_eq!(fs::read_to_string(dir.join("root.flx")).unwrap(), old);
    dir.write("checked.flx", new);
    assert_eq!(
        stdout(
            canonical_flux()
                .current_dir(dir.path())
                .args(["run-hir", "checked.flx"])
                .output()
                .unwrap()
        )
        .replace("\r\n", "\n"),
        "(10, [], count 0)\n"
    );
}

#[test]
fn applicatio_profile_retains_application_and_repairs_economia_boundaries() {
    let old = r#"{- old tokens #: .value?.valid :[] -}
inc(x:z):z := + x 1z
twice(x:z):z := + x x
n := 2n
dense := #*[n] [3z 4z]
aligned := @:2 + [1z 2z] [10z 20z]
applied := @ inc 3z
row := .{valid := 1b}
left := .{value := 7z}
right := .{value := 9z}
selected := .value?.valid row left right
message := $"{twice/: + 0z [1z 2z]} {# [+ x 1z ; x:[]]}"
tag := ".value?.valid twice/: :[]"
!^ =>
    ! print (,. dense, aligned, applied, selected, message, tag)
"#;
    let dir = TempDir::with_script("pre-economia", "root.flx", old);
    let new = stdout(migrate(dir.path(), "0.88", "current", false));
    assert_eq!(
        new,
        old.replace("#*[n]", "#* [n]")
            .replace(".value?.valid row", ".value ?.valid row")
            .replace("twice/: +", "twice /: +")
            .replace("x:[]", "x: []")
    );
    assert_eq!(fs::read_to_string(dir.join("root.flx")).unwrap(), old);
    dir.write("checked.flx", new);
    let result = canonical_flux()
        .current_dir(dir.path())
        .args(["run-hir", "checked.flx"])
        .output()
        .unwrap();
    assert_eq!(
        stdout(result).replace("\r\n", "\n"),
        "([3 4], [11 22], 4, 7, 6 0, .value?.valid twice/: :[])\n"
    );
}
