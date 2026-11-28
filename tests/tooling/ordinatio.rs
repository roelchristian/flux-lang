use crate::support::{canonical_flux, flux, piped_output, TempDir};
use std::{fs, path::Path, process::Output};

fn migration(dir: &Path, file: &str) -> Output {
    canonical_flux()
        .current_dir(dir)
        .args(["migrate", "--to", "0.41", file])
        .output()
        .unwrap()
}

fn success(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn ordo_rewrites_checked_shapes_data_and_computation_without_touching_trivia() {
    let old = concat!(
        "item :: { label : s; count : z; }; -- keep ; here\r\n",
        "scalar(x: array[z;]): array[z;] := x;\r\n",
        "record := item { label := \";{}\"; count := 9z };\r\n",
        "answer := + { x := 20z; + x 1z } 2z;\r\n",
        "!^{ ! print (.label record, .count record, ,. scalar form [] [7z], answer); };\r\n",
    );
    let dir = TempDir::with_script("ordo", "old.flx", old);
    let candidate = success(migration(dir.path(), "old.flx"));
    let text = String::from_utf8(candidate.clone()).unwrap();
    assert!(text.contains("array[z |") && text.contains("label : s,"));
    assert!(text.contains("-- keep ; here\r\n") && text.contains("\";{}\""));
    assert!(text.contains("=>") && !text.contains("!^{"));
    assert_eq!(fs::read_to_string(dir.join("old.flx")).unwrap(), old);
    dir.write("new.flx", &candidate);
    assert_eq!(success(migration(dir.path(), "new.flx")), candidate);

    for mode in ["run-hir", "profile"] {
        for optimize in ["0", "1"] {
            let old = flux()
                .current_dir(&dir)
                .args([mode, "old.flx"])
                .env("FLUX_OPTIMIZE", optimize)
                .output()
                .unwrap();
            let new = canonical_flux()
                .current_dir(&dir)
                .args([mode, "new.flx"])
                .env("FLUX_OPTIMIZE", optimize)
                .output()
                .unwrap();
            assert_eq!(old.stderr, new.stderr);
            assert_eq!(success(old), success(new));
        }
    }

    let fmt = || {
        canonical_flux()
            .current_dir(&dir)
            .args(["fmt", "new.flx"])
            .output()
            .unwrap()
    };
    let formatted = success(fmt());
    dir.write("new.flx", &formatted);
    assert_eq!(success(fmt()), formatted);
}

#[test]
fn migrate_checks_module_boundaries_and_never_executes_input() {
    let source = "<< \"./dep.flx\" : dep;\n!^{ ! print dep.answer; };\n";
    let dir = TempDir::with_script("ordo-graph", "old.flx", source);
    dir.write("dep.flx", "answer : z := 9z;\n>> (answer);\n");
    let rejected = migration(dir.path(), "old.flx");
    assert!(!rejected.status.success() && rejected.stdout.is_empty());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("dep.flx:1"));
    let dependency = success(migration(dir.path(), "dep.flx"));
    dir.write("dep.flx", dependency);
    let candidate = success(migration(dir.path(), "old.flx"));
    dir.write("new.flx", candidate);
    assert_eq!(
        success(
            canonical_flux()
                .current_dir(&dir)
                .arg("new.flx")
                .output()
                .unwrap()
        ),
        b"9\n"
    );

    // A typed script may fail at runtime. Static migration must not run it.
    let fatal = "bad : q := / 1q 0q;\n!^{ ! print bad; };\n";
    dir.write("fatal.flx", fatal);
    assert!(!success(migration(dir.path(), "fatal.flx")).is_empty());
    dir.write("untyped.flx", "x : z := \"wrong\";\n");
    let invalid = migration(dir.path(), "untyped.flx");
    assert!(!invalid.status.success() && invalid.stdout.is_empty());
    assert_eq!(fs::read_to_string(dir.join("old.flx")).unwrap(), source);
}

#[test]
fn canonical_cli_and_repl_are_strict_unless_historical_is_explicit() {
    let dir = TempDir::with_script("ordo-default", "old.flx", "x := 9z;\n");
    let result = canonical_flux()
        .current_dir(&dir)
        .args(["check", "old.flx"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("reserved in Ordo"));
    assert!(success(
        flux()
            .current_dir(&dir)
            .args(["check", "old.flx"])
            .output()
            .unwrap()
    )
    .is_empty());
    let mut command = canonical_flux();
    let repl = piped_output(
        &mut command,
        b"bad := 8z;\nx := 9z\n:type x\n:view + x 1z\n:quit\n",
    );
    assert!(repl.status.success());
    assert!(String::from_utf8_lossy(&repl.stderr).contains("reserved in Ordo"));
    assert_eq!(repl.stdout, b"z\n10 : z\n");
}

#[test]
fn inline_items_and_row_tails_keep_their_distinct_separators() {
    let input = "get(x:.{ key:s; value:z; | ~r }):z := .value x; !^{ ! print get .{ key := \"x\"; value := 9z; extra := 1n }; };\n";
    let dir = TempDir::with_script("ordo-inline", "old.flx", input);
    let migrated = success(migration(dir.path(), "old.flx"));
    assert!(String::from_utf8_lossy(&migrated).contains("value:z, | ~r"));
    dir.write("new.flx", migrated);
    assert_eq!(
        success(
            canonical_flux()
                .current_dir(&dir)
                .args(["run-hir", "new.flx"])
                .output()
                .unwrap()
        ),
        b"9\n"
    );
}

#[test]
fn a_new_math_import_has_an_actionable_two_stage_path() {
    let dir = TempDir::with_script(
        "ordo-sqrt",
        "old.flx",
        "root := ^/ 4r;\n!^{ ! print root; };\n",
    );
    let rejected = migration(dir.path(), "old.flx");
    assert!(!rejected.status.success() && rejected.stdout.is_empty());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("--to 0.40"));
    let first = success(
        canonical_flux()
            .current_dir(&dir)
            .args(["migrate", "--to", "0.40", "old.flx"])
            .output()
            .unwrap(),
    );
    dir.write("concordia.flx", first);
    let second = success(migration(dir.path(), "concordia.flx"));
    dir.write("ordo.flx", second);
    assert_eq!(
        success(
            canonical_flux()
                .current_dir(&dir)
                .args(["run-hir", "ordo.flx"])
                .output()
                .unwrap()
        ),
        b"2\n"
    );
}

#[test]
fn migrate_signa_preserves_ordo_tokens_comments_and_checked_execution() {
    let source = r#"-- @>~ @>^ @># @>* are ordinary comment text
sq : z -> z => @** . .
invert : b -> b => @~ .
count : [z] -> n => @# .
back/2 : z -> z -> z => @>~ -
inc : z -> z => + . 1z
plus2 := @>^ 2n &inc
flip : (z -> z -> z) -> z -> z -> z := &@>~
label := "@>~ @** ;"
!^ =>
    ! print (sq 5z, invert 0b, count [8z], back 3z 8z, @ plus2 4z, @@ (@ flip &-) (3z, 8z), label)
"#;
    let dir = TempDir::with_script("signa", "old.flx", source);
    let candidate = success(
        canonical_flux()
            .current_dir(&dir)
            .args(["migrate", "--to", "0.42", "old.flx"])
            .output()
            .unwrap(),
    );
    assert_eq!(fs::read_to_string(dir.join("old.flx")).unwrap(), source);
    let text = String::from_utf8(candidate.clone()).unwrap();
    assert!(text.starts_with("-- @>~ @>^ @># @>* are ordinary comment text\n"));
    assert!(text.contains(r#""@>~ @** ;""#));
    for migrated in [
        "=> @* * . .",
        "=> @ ~ .",
        "=> @ # .",
        "=> @~ -",
        ":= @** 2n &inc",
        ":= &@~",
    ] {
        assert!(text.contains(migrated), "{migrated}: {text}");
    }
    // Older migration targets continue to produce source for those targets.
    assert_eq!(success(migration(dir.path(), "old.flx")), source.as_bytes());
    dir.write("new.flx", candidate);
    for cmd in ["run-hir", "profile"] {
        let old = flux()
            .current_dir(&dir)
            .args([cmd, "old.flx"])
            .output()
            .unwrap();
        let new = canonical_flux()
            .current_dir(&dir)
            .args([cmd, "new.flx"])
            .output()
            .unwrap();
        assert_eq!(old.stderr, new.stderr);
        assert_eq!(success(old), b"(25, 1b, 1, 5, 6, 5, @>~ @** ;)\n");
        assert_eq!(success(new), b"(25, 1b, 1, 5, 6, 5, @>~ @** ;)\n");
    }
    let format = || {
        success(
            canonical_flux()
                .current_dir(&dir)
                .args(["fmt", "new.flx"])
                .output()
                .unwrap(),
        )
    };
    dir.write("new.flx", format());
    let next = format();
    assert_eq!(fs::read(dir.join("new.flx")).unwrap(), next);
}

#[test]
fn migrate_signa_accepts_a_current_dependency_without_reinterpreting_it() {
    let dir = TempDir::with_script(
        "signa-module",
        "root.flx",
        r#"<< "./dep.flx" : dep
back := @>~ &-
!^ =>
    ! print (@@ back (dep.add3 2z, 9z))
"#,
    );
    dir.write(
        "dep.flx",
        "inc : z -> z => + . 1z\nadd3 : z -> z => @** 3n inc\n>> (add3)\n",
    );
    let migrated = success(
        canonical_flux()
            .current_dir(&dir)
            .args(["migrate", "--to", "0.42", "root.flx"])
            .output()
            .unwrap(),
    );
    dir.write("signa.flx", migrated);
    assert_eq!(
        success(
            canonical_flux()
                .current_dir(&dir)
                .arg("signa.flx")
                .output()
                .unwrap()
        ),
        b"4\n"
    );
}
