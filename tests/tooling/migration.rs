use crate::support::{configure_execution, script_command, script_output, TempDir};
use flux_lang::{migrate_path, MigrationTarget};
use std::fs;

#[test]
fn concordia_rewrites_only_bound_aliases_and_does_not_write_or_execute() {
    let source = concat!(
        "--- take and ^/ in a comment\r\n",
        "person :: { take : z; };\r\n",
        "kept := person { take := 5z; };\r\n",
        "fallback: z^s := ^1 7z;\r\n",
        "power := (^ 3z 2n);\r\n",
        "root := &^/;\r\n",
        "head/1 : [z] -> [z] => take 2n .\r\n",
        "cols := tr [[1z 2z] [3z 4z]];\r\n",
        "joined := flat [[1z] [2z]];\r\n",
        "zipped := &: [1z] [2z];\r\n",
        "inner := =>\r\n",
        "    take(x: z): z := + x 2z\r\n",
        "    take 3z\r\n",
        "!^ =>\r\n",
        "    ! print \"take ^/ flat &: @? @*\"\r\n",
        "    ! print (power, @ root 4z, head [7z 8z 9z], .take kept)\r\n",
        "    ! print (cols, joined, zipped, inner, fallback)\r\n",
    );
    let directory = TempDir::with_script("flux-concordia", "legacy.flx", source);
    let old = directory.join("legacy.flx");
    let output = script_output(&directory, ["migrate", "--to", "0.40"], "legacy.flx");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let rewritten = String::from_utf8(output.stdout).unwrap();
    assert!(rewritten.starts_with("<< \"math\"\r\n"));
    for part in [
        "--- take and ^/ in a comment\r\n",
        "person :: { take : z; }",
        "person { take := 5z; }",
        "fallback: z^s := ^1 7z",
        "(** 3z 2n)",
        "&math.sqrt",
        "head/1 : [z] -> [z] => [: 2n .",
        "cols := |:",
        "joined := ,.",
        "zipped := *.",
        "    take 3z",
        "    ! print \"take ^/ flat &: @? @*\"",
    ] {
        assert!(rewritten.contains(part), "missing {part:?} in {rewritten}");
    }
    assert_eq!(fs::read_to_string(&old).unwrap(), source);
    let new = directory.write("current.flx", &rewritten);
    assert_eq!(
        migrate_path(new, MigrationTarget::Concordia).unwrap(),
        rewritten
    );
    for mode in [None, Some("run-hir")] {
        for generic in [false, true] {
            let run = |file| {
                let mut command = script_command(&directory, mode, file);
                configure_execution(&mut command, generic, &[]);
                let output = command.output().unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                output.stdout
            };
            assert_eq!(run("legacy.flx"), run("current.flx"));
        }
    }
}

#[test]
fn concordia_resolves_math_import_alias_without_touching_dependencies() {
    let directory = TempDir::new("flux-concordia-import");
    let dependency = "value : r := ^/ 4z\n>> (value)\n";
    directory.write("native_name.flx", dependency);
    let root = concat!(
        "<< \"./native_name.flx\" : math\n",
        "root := ^/ 9z\n",
        "same := (math.value, root)\n",
        "!^ =>\n",
        "    ! print same\n",
    );
    let original = directory.write("old.flx", root);
    let migrated = migrate_path(original, MigrationTarget::Concordia).unwrap();
    assert!(
        migrated.starts_with("<< \"math\" : concordia_math1\n"),
        "{migrated}"
    );
    assert!(migrated.contains("root := concordia_math1.sqrt 9z"));
    directory.write("new.flx", migrated);
    assert_eq!(
        fs::read_to_string(directory.join("native_name.flx")).unwrap(),
        dependency
    );
    assert_eq!(
        script_output(&directory, ["run-hir"], "old.flx").stdout,
        script_output(&directory, ["run-hir"], "new.flx").stdout
    );
    let aliased = directory.write("with_math.flx", "<< \"math\" : m\nx := ^/ 4z\n");
    assert_eq!(
        migrate_path(aliased, MigrationTarget::Concordia).unwrap(),
        "<< \"math\" : m\nx := m.sqrt 4z\n"
    );
}

#[test]
fn concordia_reports_tacit_compatibility_site_when_rewrite_is_unsafe() {
    let directory = TempDir::with_script(
        "flux-concordia-tacit",
        "old.flx",
        "f : z -> z := &{ @? + . };\n",
    );
    let output = script_output(&directory, ["migrate", "--to", "0.40"], "old.flx");
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("old.flx:1:"));
    assert!(error.contains("cannot safely migrate first-class tacit `@?`"));
}

#[test]
fn concordia_refuses_a_shadowed_replacement_without_printing_changed_source() {
    for source in [
        concat!(
            "sect(a: n, b: n, xs: [z]): [z] := [99z]\n",
            "result := slice 1n 1n [6z 7z]\n",
            "!^ =>\n",
            "    ! print result\n",
        ),
        concat!(
            "result := =>\n",
            "    sect(a: n, b: n, xs: [z]): [z] := [99z]\n",
            "    cut: n -> n -> [z] -> [z] := &slice\n",
            "    @@ cut (1n, 1n, [6z 7z])\n",
            "!^ =>\n",
            "    ! print result\n",
        ),
    ] {
        let directory = TempDir::with_script("flux-concordia-shadow", "old.flx", source);
        let old = script_output(&directory, ["run-hir"], "old.flx");
        assert!(
            old.status.success(),
            "{}",
            String::from_utf8_lossy(&old.stderr)
        );
        assert_eq!(old.stdout, b"[6]\n");
        let output = script_output(&directory, ["migrate", "--to", "0.40"], "old.flx");
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            error.contains("cannot safely migrate `slice` to `sect`"),
            "{error}"
        );
        assert_eq!(
            fs::read_to_string(directory.join("old.flx")).unwrap(),
            source
        );
    }
}

#[test]
fn concordia_does_not_introduce_a_math_import_that_may_rebind_native_errors() {
    let directory = TempDir::with_script(
        "flux-concordia-owner",
        "old.flx",
        "<< \"stat\"\nresult : z^staterr := ^0 range\nroot := ^/ 4z\n",
    );
    let output = script_output(&directory, ["migrate", "--to", "0.40"], "old.flx");
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains("native error constructor's owner"),
        "{error}"
    );
}

#[test]
fn lexis_separates_historical_punctuation_without_editing_trivia() {
    let old_source = concat!(
        "plus/1 : z -> z => + . 1z\n",
        "row :: { x : z -> z; };\n",
        "get(r: row): z := @.x r 7z\n",
        "exposed := @&plus 3z -- keep @&plus and @.x here\n",
        "fetched := get row { x := &plus; }\n",
        "!^ =>\n",
        "    ! print (exposed, fetched, \"@&plus @.x\")\n",
    );
    let directory = TempDir::with_script("flux-lexis", "old.flx", old_source);
    let new_source = migrate_path(directory.join("old.flx"), MigrationTarget::Concordia).unwrap();
    assert!(new_source.contains("get(r: row): z := @ .x r 7z"));
    assert!(new_source.contains("@ &plus 3z -- keep @&plus and @.x here"));
    assert!(new_source.contains(r#""@&plus @.x""#));
    let names = |tokens: Vec<flux_lang::lexer::Token>| {
        tokens
            .into_iter()
            .map(|token| token.text)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(flux_lang::lexer::lex(old_source).unwrap()),
        names(flux_lang::lexer::lex_canonical(&new_source).unwrap())
    );
    directory.write("new.flx", &new_source);
    let run = |name| {
        let output = script_output(&directory, ["run-hir"], name);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    assert_eq!(run("old.flx"), run("new.flx"));
    let formatted = crate::support::format_historical(old_source).unwrap();
    assert_eq!(
        names(flux_lang::lexer::lex(old_source).unwrap()),
        names(flux_lang::lexer::lex_canonical(&formatted).unwrap())
    );
    assert_eq!(
        crate::support::format_historical(&formatted).unwrap(),
        formatted
    );
}

#[test]
fn vicinia_compound_does_not_change_preexisting_migration_candidates() {
    let source = concat!(
        "count(xs:[z]):n := # xs\r\n",
        "\r\n",
        "!^ =>\r\n",
        "    ! print (\"@[]\", @ &count[]) -- @[] here is comment text\r\n",
    );
    let directory = TempDir::with_script("flux-vicinia-migration", "old.flx", source);
    for version in ["0.40", "0.41", "0.42", "0.45", "0.46"] {
        let output = script_output(&directory, ["migrate", "--to", version], "old.flx");
        assert!(output.status.success(), "{version}: {output:?}");
        assert_eq!(output.stdout, source.as_bytes(), "{version}");
    }
    assert_eq!(
        fs::read(directory.join("old.flx")).unwrap(),
        source.as_bytes()
    );
    let output = script_output(&directory, ["--canonical-syntax", "run-hir"], "old.flx");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"(@[], 0)\n");
}

#[test]
fn old_at_followed_by_an_empty_sequence_was_not_a_callable_form() {
    let plain = "output := @[] 1z\n";
    let reified = concat!(
        "keep(f:(z -> z) -> z -> z, xs:[z]):[z] := xs\n",
        "output := keep &@[]\n",
    );
    let raised = concat!("output := ^ =>\n", "    @[] (^: \"stopped\")\n",);
    for (source, message) in [
        (plain, "cannot unify ["),
        (reified, "@ is a special form, not a function reference"),
        (raised, "cannot unify ["),
    ] {
        let directory = TempDir::with_script("flux-vicinia-old-apply", "old.flx", source);
        let output = script_output(&directory, ["--historical-syntax", "check"], "old.flx");
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{output:?}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{output:?}"
        );
        // Spacing is still the explicit way to request ordinary application
        // rather than the canonical contiguous window operator.
        directory.write("spaced.flx", source.replace("@[]", "@ []"));
        let spaced = script_output(&directory, ["--canonical-syntax", "check"], "spaced.flx");
        assert!(
            !spaced.status.success() && spaced.stdout.is_empty(),
            "{spaced:?}"
        );
        assert!(
            String::from_utf8_lossy(&spaced.stderr).contains(message),
            "{spaced:?}"
        );
    }
}

#[test]
fn vicinitas_migration_binds_only_old_application_and_list_tokens() {
    let source = concat!(
        "-- Leave @[ @[] @[: here untouched.\r\n",
        "answer : z^s := ^ =>\r\n",
        "    @[ ^: \"stop\"] 9z\r\n",
        "commented : z^s := ^ =>\r\n",
        "    @[-- Keep the comment at its authored boundary.\r\n",
        "      ^: \"commented\"] 9z\r\n",
        "clip : () -> ([z] -> [z]) => @[: 1n\r\n",
        "windows := @[] 2n &+/ [1z 2z 4z]\r\n",
        "words := \"@[ @[] @[:\"\r\n",
        "!^ =>\r\n",
        "    ! print (answer, commented, @ (clip ()) [7z 8z], windows, words)\r\n",
    );
    let directory = TempDir::with_script("flux-vicinitas-boundaries", "old.flx", source);
    let output = script_output(&directory, ["migrate", "--to", "0.48"], "old.flx");
    assert!(output.status.success(), "{output:?}");
    let candidate = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        candidate,
        source
            .replace("    @[ ^:", "    @ [ ^:")
            .replace("    @[--", "    @ [--")
    );
    assert_eq!(
        fs::read(directory.join("old.flx")).unwrap(),
        source.as_bytes()
    );
    directory.write("current.flx", candidate);
    for mode in [
        ["--canonical-syntax"].as_slice(),
        &["--canonical-syntax", "run-hir"],
    ] {
        let run = script_output(&directory, mode.iter().copied(), "current.flx");
        assert!(run.status.success() && run.stderr.is_empty(), "{run:?}");
        assert_eq!(
            run.stdout,
            b"(err stop, err commented, [7], [3 6], @[ @[] @[:)\n"
        );
    }
}

#[test]
fn vicinitas_migration_is_read_only_and_does_not_guess_new_syntax() {
    let root = "<< \"./library.flx\" : old\n!^ =>\n    ! print old.answer\n";
    let library = "answer : z^s := ^ =>\n    @[ ^: \"stop\"] 9z\n>> (answer)\n";
    let directory = TempDir::with_script("flux-vicinitas-graph", "old.flx", root);
    let lib_path = directory.write("library.flx", library);
    let blocked = script_output(&directory, ["migrate", "--to", "0.48"], "old.flx");
    assert!(
        !blocked.status.success() && blocked.stdout.is_empty(),
        "{blocked:?}"
    );
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("library.flx:2"));
    assert_eq!(fs::read_to_string(&lib_path).unwrap(), library);
    let repaired = migrate_path(&lib_path, MigrationTarget::Vicinitas).unwrap();
    assert_eq!(repaired, library.replace("@[ ^:", "@ [ ^:"));
    assert_eq!(fs::read_to_string(&lib_path).unwrap(), library);
    directory.write("library.flx", repaired);
    assert_eq!(
        migrate_path(directory.join("old.flx"), MigrationTarget::Vicinitas).unwrap(),
        root
    );

    // Migration is deliberately a 0.47 reader, not a type-directed retry
    // under current syntax. A new use of the operator needs no migration.
    directory.write("new.flx", "total := @[ &+/ [1z 2z]\n");
    let current = script_output(&directory, ["--canonical-syntax", "check"], "new.flx");
    assert!(current.status.success(), "{current:?}");
    let old = script_output(&directory, ["migrate", "--to", "0.48"], "new.flx");
    assert!(!old.status.success() && old.stdout.is_empty(), "{old:?}");
}

#[test]
fn textus_migration_separates_old_cardinality_without_rewriting_literal_text() {
    let source = concat!(
        "-- Preserve #\"in a comment\".\r\n",
        "length := #\"café\"\r\n",
        "quoted := \"inside #\\\"a string\\\"\"\r\n",
        "adjacent := [\"\"\"a\"]\r\n",
        "!^ =>\r\n",
        "    ! print (length, quoted, # adjacent)\r\n",
    );
    let dir = TempDir::with_script("flux-textus-migration", "old.flx", source);
    let output = script_output(&dir, ["migrate", "--to", "0.52"], "old.flx");
    assert!(output.status.success(), "{output:?}");
    let updated = String::from_utf8(output.stdout).unwrap();
    assert_eq!(updated, source.replace("#\"café\"", "# \"café\""));
    assert_eq!(fs::read(dir.join("old.flx")).unwrap(), source.as_bytes());
    dir.write("new.flx", updated);
    for mode in [
        ["--canonical-syntax"].as_slice(),
        &["--canonical-syntax", "run-hir"],
    ] {
        let run = script_output(&dir, mode.iter().copied(), "new.flx");
        assert!(run.status.success() && run.stderr.is_empty(), "{run:?}");
        assert_eq!(run.stdout, b"(4, inside #\"a string\", 2)\n");
    }
}

#[test]
fn textus_migration_checks_the_import_graph_without_editing_it() {
    let root = "<< \"./library.flx\" : old\n!^ =>\n    ! print old.size\n";
    let library = "size : n := #\"old\"\n>> (size)\n";
    let dir = TempDir::with_script("flux-textus-migration-graph", "old.flx", root);
    let lib = dir.write("library.flx", library);
    let blocked = script_output(&dir, ["migrate", "--to", "0.52"], "old.flx");
    assert!(
        !blocked.status.success() && blocked.stdout.is_empty(),
        "{blocked:?}"
    );
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("library.flx:1"));
    assert_eq!(fs::read_to_string(&lib).unwrap(), library);
    let repaired = migrate_path(&lib, MigrationTarget::Textus).unwrap();
    assert_eq!(repaired, "size : n := # \"old\"\n>> (size)\n");
    dir.write("library.flx", repaired);
    assert_eq!(
        migrate_path(dir.join("old.flx"), MigrationTarget::Textus).unwrap(),
        root
    );
}

#[test]
fn textus_migration_separates_a_compact_pipeline_placeholder_from_a_string() {
    let source = concat!(
        "repeat(x: s): s := x\r\n",
        "message := | =>\r\n",
        "    &repeat\r\n",
        "    @ $\"hello\" -- a pre-Textus placeholder followed by text\r\n",
        "!^ =>\r\n",
        "    ! print message\r\n",
    );
    let dir = TempDir::with_script("flux-textus-dollar-migration", "old.flx", source);
    let old = script_output(&dir, ["--historical-syntax"], "old.flx");
    assert!(old.status.success(), "{old:?}");
    assert_eq!(old.stdout, b"hello\n");
    let output = script_output(&dir, ["migrate", "--to", "0.52"], "old.flx");
    assert!(output.status.success(), "{output:?}");
    let updated = String::from_utf8(output.stdout).unwrap();
    assert_eq!(updated, source.replace("@ $\"hello\"", "@ $ \"hello\""));
    assert_eq!(fs::read(dir.join("old.flx")).unwrap(), source.as_bytes());
    dir.write("new.flx", updated);
    let new = script_output(&dir, ["--canonical-syntax", "run-hir"], "new.flx");
    assert!(new.status.success(), "{new:?}");
    assert_eq!(new.stdout, old.stdout);
}
