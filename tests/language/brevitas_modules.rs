use crate::support::{canonical_flux, TempDir};
use std::fs;

#[test]
fn compact_module_clauses_link_exported_values_callables_and_types() {
    let script = TempDir::with_script(
        "flux-brevitas-modules",
        "main.flx",
        r#"<< "./module.flx" : m
!^ =>
    ! print (m.root 9q, m.value, m.answer)
"#,
    );
    let path = script.path().join("module.flx");
    for exports in [">> root value item", ">> (root, value, item)"] {
        fs::write(
            &path,
            format!(
                r#"<< math : named
{exports}
item ::
    | answer
root : q -> r => named.sqrt
value : z := 6z
"#,
            ),
        )
        .unwrap();
        let formatted = canonical_flux()
            .args(["fmt", "module.flx"])
            .current_dir(script.path())
            .output()
            .unwrap();
        assert!(
            formatted.status.success(),
            "{}",
            String::from_utf8_lossy(&formatted.stderr)
        );
        let text = String::from_utf8(formatted.stdout).unwrap();
        assert!(text.starts_with("<< math : named\n"), "{text}");
        assert!(text.contains(exports.trim()), "{text}");
        fs::write(&path, text).unwrap();
        for mode in [&["check"][..], &["run-hir"][..], &[][..]] {
            let output = canonical_flux()
                .args(mode)
                .arg("main.flx")
                .current_dir(script.path())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{mode:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let expected = if mode == ["check"] {
                ""
            } else {
                "(3, 6, answer)\n"
            };
            assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
        }
    }
}

#[test]
fn compact_exports_preserve_policy_checks_and_do_not_consume_following_rows() {
    let program = flux_lang::parser::parse(">> root\nroot : z := 3z\n").unwrap();
    assert_eq!(program.exports, ["root"]);
    for (source, diagnostic) in [
        ("<< geometry\n", "unknown native namespace"),
        (">>\nroot : z := 3z\n", "expected identifier"),
        (">> root root\nroot : z := 3z\n", "duplicate export"),
        (">> root\nroot := 3z\n", "requires a complete signature"),
        (">> root, other\nroot : z := 3z\n", "expected newline"),
    ] {
        let result = flux_lang::parser::parse(source);
        let Err(err) = result else {
            panic!("invalid module clause should not parse");
        };
        assert!(err.to_string().contains(diagnostic), "{err}");
    }
}

#[test]
fn separating_historical_selector_tokens_preserves_prefix_application_order() {
    // The explicit space is the portable spelling, not a refactoring into
    // the newer left-to-right path traversal.
    let legacy = r#"root := .{inner := .{outer := 3z}}
value := .outer.inner root
!^ =>
    ! print value
"#;
    let canonical = legacy.replace(".outer.inner root", ".outer .inner root");
    let old =
        flux_lang::run_source_with_syntax(legacy, flux_lang::SyntaxPolicy::Historical).unwrap();
    let new = flux_lang::run_source(&canonical).unwrap();
    assert_eq!(old.stdout, "3\n");
    assert_eq!(old.stdout, new.stdout);
}
