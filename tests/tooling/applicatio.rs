use crate::support::{canonical_flux, TempDir};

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
    let output = canonical_flux()
        .current_dir(dir.path())
        .args(["run-hir", "root.flx"])
        .output()
        .unwrap();
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    assert_eq!(output.stdout, b"(5, 5, 5, 18)\n");
}
