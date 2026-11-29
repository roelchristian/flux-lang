use crate::support::{canonical_flux, TempDir};

#[test]
fn utf8_literals_preserve_scalars_without_normalization() {
    let source = r#"
-- Καλημέρα, 日本語, Æternitas.
!^ =>
    ! print "Šventoji — 日本語"
    ! print 'é'
    ! print (# "é", # "e\u{0301}", = "é" "e\u{0301}")
    ! print "café\n日本語"
"#;
    let fixture = TempDir::with_script("flux-textus-unicode", "main.flx", source);
    for mode in ["", "run-hir"] {
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args([mode].into_iter().filter(|mode| !mode.is_empty()))
            .arg("main.flx")
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "Šventoji — 日本語\né\n(1, 2, 0b)\ncafé\n日本語\n"
        );
    }
}

#[test]
fn unicode_is_restricted_to_payloads_and_never_implicitly_normalized() {
    for (source, expected) in [
        ("café := 1n", "non-ASCII source"),
        ("x := 1n\u{00a0}", "non-ASCII source"),
        ("x := 'e\u{0301}'", "exactly one Unicode scalar"),
        ("x := \"é\u{202e}\"", "bidirectional control"),
        ("-- café \u{200e}\nx := 1n", "bidirectional control"),
    ] {
        let fixture = TempDir::with_script("flux-textus-invalid-unicode", "main.flx", source);
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(["check", "main.flx"])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(expected),
            "{error}"
        );
    }
}
