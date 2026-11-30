use crate::support::{canonical_flux, TempDir};

fn command(args: &[&str]) -> String {
    let output = canonical_flux().args(args).output().expect("invoke Flux");
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("CLI uses UTF-8")
}

#[test]
fn help_distinguishes_surface_roles_concrete_identities_and_parser_lowering() {
    let map = command(&["doc", "@:"]);
    assert!(map.contains("Operation role: contextual Map."));
    assert!(map.contains("Action -> `act.map`"));
    assert!(map.contains("stream -> `stream.map`"));
    assert!(map.contains("Shared builtin identity: Map"));
    assert!(map.contains("Ordinary callback operands: 1 (arity 1)."));
    assert!(map.contains("2 literals -> `arr.rank2` (3 written operands)"));
    let replace = command(&["doc", ".="]);
    assert!(replace.contains("immutable structural replacement"));
    assert!(replace.contains("`rec.set`"));
    assert!(replace.contains("`arr.scatter`"));
    let transform = command(&["doc", ".@"]);
    assert!(transform.contains("immutable structural transformation"));
    assert!(transform.contains("`rec.over`"));
    let reduce = command(&["doc", "@/"]);
    assert!(reduce.contains("2 to 16 literals -> `arr.reds`"));

    let apply = command(&["doc", "@"]);
    assert!(apply.contains("Builtin identity: Apply."));
    assert!(apply.contains("Tacit callback operands:"));
    assert!(!apply.contains("Ordinary callback operands:"));

    let rank = command(&["doc", "@#"]);
    assert!(rank.contains("Identity: parser-lowered Rank; uses `arr.rankmap`"));
    let builtin = command(&["doc", "arr.rankmap"]);
    assert!(builtin.contains("Builtin identity: ArrayRankMap."));
    let alias = command(&["doc", "arr.rank"]);
    assert!(alias.contains("Requested alias: arr.rank"));
    assert!(alias.contains("Builtin identity: ArrayRankMap."));
}

#[test]
fn static_dispatch_help_agrees_with_checked_hir() {
    let program = TempDir::with_script(
        "flux-operation-catalogue",
        "main.flx",
        r#"
<< "stream"
<< "act"
inc(x:z):z := + x 1z
next(x:z):?z := ?1 (inc x)
opts := @>> next (?1 3z)
lazy := @: inc (stream.from [2z 3z])
plan := @: inc (act.pure 3z)
cols := +/[1] [| [1z 2z] [3z 4z]]
changed := .@ .a (+ _ 2z) (.= .a 2z .{a := 1z})
"#,
    );
    let path = program.path().join("main.flx");
    let hir = command(&["hir", path.to_str().expect("UTF-8 path")]);
    for (surface, qualified, identity) in [
        ("@>>", "opt.bind", "OptBind"),
        ("@:", "stream.map", "StreamMap"),
        ("@:", "act.map", "ActionMap"),
        ("+/", "arr.sum_axis", "ArraySumAxis"),
        (".=", "rec.set", "RecSet"),
        (".@", "rec.over", "RecOver"),
    ] {
        let help = command(&["doc", surface]);
        assert!(help.contains(&format!("`{qualified}`")), "{help}");
        let kernel = command(&["doc", qualified]);
        assert!(
            kernel.contains(&format!("Builtin identity: {identity}.")),
            "{kernel}"
        );
        assert!(hir.contains(&format!("    {identity},")), "{hir}");
    }
    assert!(!hir.contains("ContextBind,"));
}
