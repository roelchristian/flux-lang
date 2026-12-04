use crate::support::{canonical_flux, TempDir};
use flux_lang::{
    builtins::{lookup, syntax_form, Availability},
    hir::{CoreOp, ExprKind, Target},
    semantic::{prepare, Mode},
};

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
fn operation_metadata_preserves_identities_arities_and_aliases() {
    for (name, identity, arity) in [
        ("@:", CoreOp::Map, 2),
        ("@", CoreOp::Apply, 2),
        ("@/", CoreOp::Reduce, 2),
        ("rec.set", CoreOp::RecSet, 3),
        ("rec.over", CoreOp::RecOver, 3),
        ("arr.scatter", CoreOp::ArrayScatter, 4),
        ("arr.rankmap", CoreOp::ArrayRankMap, 3),
        ("arr.rank2", CoreOp::ArrayRankPair, 4),
        ("arr.reds", CoreOp::ArrayReduceAxes, 3),
    ] {
        let info = lookup(name).unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(info.op, Some(identity), "{name}");
        assert_eq!(info.arity, arity, "{name}");
        assert_eq!(info.availability, Availability::Runtime, "{name}");
    }
    assert_eq!(lookup("arr.rank"), lookup("arr.rankmap"));
    let rank = syntax_form("@#").expect("registered rank modifier");
    assert_eq!(rank.arity, Some(2));
    assert!(rank.ordinary && rank.referenceable);
}

#[test]
fn cli_renders_operation_roles_and_callback_metadata() {
    let help = command(&["doc", "@:"]);
    for fragment in [
        "Operation role: contextual Map.",
        "Action -> `act.map`",
        "stream -> `stream.map`",
        "Ordinary callback operands: 1 (arity 1).",
    ] {
        assert!(help.contains(fragment), "{fragment}: {help}");
    }
}

#[test]
fn catalogue_identities_agree_with_checked_hir_and_cli_rendering() {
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
    let source = std::fs::read_to_string(program.join("main.flx")).unwrap();
    let parsed = flux_lang::parser::parse(&source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let identities: std::collections::HashSet<_> = prepared
        .hir()
        .arena
        .iter()
        .filter_map(|node| match node.kind {
            ExprKind::Call(Target::Builtin(identity), _) => Some(identity),
            _ => None,
        })
        .collect();
    for (qualified, identity) in [
        ("opt.bind", CoreOp::OptBind),
        ("stream.map", CoreOp::StreamMap),
        ("act.map", CoreOp::ActionMap),
        ("arr.sum_axis", CoreOp::ArraySumAxis),
        ("rec.set", CoreOp::RecSet),
        ("rec.over", CoreOp::RecOver),
    ] {
        assert_eq!(lookup(qualified).unwrap().op, Some(identity), "{qualified}");
        assert!(
            identities.contains(&identity),
            "{qualified}: {identities:?}"
        );
    }
    assert!(!identities.contains(&CoreOp::ContextBind));

    // The structured checks own semantic identity. One invocation retains the
    // public HIR renderer contract without re-running help for every kernel.
    let path = program.path().join("main.flx");
    let rendered = command(&["hir", path.to_str().expect("UTF-8 path")]);
    assert!(rendered.contains("HirProgram") && rendered.contains("ActionMap"));
}
