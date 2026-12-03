use crate::support::{canonical_flux, flux, piped_output, TempDir};

#[test]
fn canonical_cli_and_repl_reject_historical_execution() {
    let dir = TempDir::with_script("ordo-default", "old.flx", "x := 9z;\n");
    let result = canonical_flux()
        .current_dir(&dir)
        .args(["check", "old.flx"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("reserved in Ordo"));
    let ignored = flux()
        .current_dir(&dir)
        .env("FLUX_HISTORICAL_SYNTAX", "1")
        .args(["check", "old.flx"])
        .output()
        .unwrap();
    assert_eq!(ignored.stderr, result.stderr);
    let retired = flux()
        .current_dir(&dir)
        .args(["--historical-syntax", "check", "old.flx"])
        .output()
        .unwrap();
    assert!(!retired.status.success() && retired.stdout.is_empty());
    assert!(String::from_utf8_lossy(&retired.stderr).contains("historical execution was retired"));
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
fn archived_migration_command_refuses_without_reading_or_writing_source() {
    let source = "x := 9z;\n";
    let dir = TempDir::with_script("archived-migration", "old.flx", source);
    for arguments in [
        &["migrate", "--to", "0.41", "old.flx"][..],
        &[
            "migrate",
            "--from",
            "0.41",
            "--to",
            "current",
            "--graph",
            "missing.flx",
        ][..],
    ] {
        let output = flux().current_dir(&dir).args(arguments).output().unwrap();
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{output:?}"
        );
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("pinned converter") && error.contains("docs/migration.md"),
            "{error}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("old.flx")).unwrap(),
            source
        );
    }
}

#[test]
fn inline_items_and_row_tails_keep_their_distinct_separators() {
    let source = concat!(
        "get(x:.{ key:s, value:z, | ~r }):z := .value x\n",
        "!^ =>\n",
        "    ! print get .{ key := \"x\", value := 9z, extra := 1n }\n",
    );
    let dir = TempDir::with_script("ordo-inline", "main.flx", source);
    let output = canonical_flux()
        .current_dir(&dir)
        .args(["run-hir", "main.flx"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"9\n");
}
