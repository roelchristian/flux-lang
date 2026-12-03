use flux_lang::{
    builtin_documentation,
    builtins::{self, Availability, Builtin, REGISTRY},
    lexer,
};
use std::collections::{BTreeMap, BTreeSet};

const NAMESPACES: &[&str] = &[
    "arr",
    "cx",
    "dist",
    "infer",
    "lin",
    "math",
    "num",
    "poly",
    "reg",
    "rng",
    "stat",
    "statistics",
    "stats",
];

fn qualified_entries() -> BTreeMap<String, (&'static Builtin, &'static str)> {
    let mut entries = BTreeMap::new();
    for &module in NAMESPACES {
        let members = builtins::module_items(module).expect("registered native namespace");
        let mut names = BTreeSet::new();
        for (member, arity) in members {
            assert!(names.insert(member), "duplicate export: {module}.{member}");
            let name = format!("{module}.{member}");
            let spec = builtins::lookup(&name).unwrap_or_else(|| panic!("unregistered: {name}"));
            assert_eq!(spec.arity, arity, "{name}");
            entries.insert(name, (spec, "namespace"));
        }
        assert!(!names.is_empty(), "empty mathematical namespace {module}");
    }
    // Some qualified registry spellings are compiler lowering targets, not
    // names admitted through a source import. Do not count them as exports.
    for spec in REGISTRY {
        for name in std::iter::once(spec.canonical).chain(spec.aliases.iter().copied()) {
            if let Some((module, _)) = name.split_once('.') {
                if NAMESPACES.contains(&module) {
                    entries.entry(name.to_owned()).or_insert((spec, "registry"));
                }
            }
        }
    }
    entries
}

#[test]
fn mathematica_census() {
    println!("name\tvisibility\tavailability\tcanonical\tidentity\tarity\trule\tshape\teffect\tsignatures");
    for (name, (spec, visibility)) in qualified_entries() {
        assert_eq!(builtins::lookup(&name), Some(spec), "{name}");
        let doc = builtin_documentation(Some(&name)).unwrap_or_else(|| panic!("no help: {name}"));
        let arity = format!("Arity: {}", spec.arity);
        assert!(doc.lines().any(|line| line == arity), "{name}: {doc}");
        let signatures = doc
            .lines()
            .filter_map(|line| {
                line.strip_prefix("Signature: ")
                    .or_else(|| line.strip_prefix("Scalar signature: "))
            })
            .collect::<Vec<_>>()
            .join(" | ");
        println!(
            "{name}\t{visibility}\t{:?}\t{}\t{:?}\t{}\t{:?}\t{:?}\t{:?}\t{signatures}",
            spec.availability,
            spec.canonical,
            spec.op,
            spec.arity,
            spec.rule,
            spec.shape,
            spec.effect
        );
    }
}

#[test]
fn mathematica_compatibility_identity_is_not_a_successor_claim() {
    let entries = qualified_entries();
    for module in ["stats", "statistics"] {
        for (member, canonical) in [
            ("avg", "avg"),
            ("mean", "avg"),
            ("pct", "pct"),
            ("sd", "sd"),
            ("cor", "cor"),
        ] {
            let (alias, visibility) = entries[&format!("{module}.{member}")];
            assert_eq!(visibility, "namespace");
            assert_eq!(alias.canonical, canonical);
            assert_eq!(Some(alias), builtins::lookup(canonical));
        }
    }
    assert_eq!(entries["stat.avg"].0, entries["stats.avg"].0);
    assert_eq!(entries["stat.pct"].0, entries["stats.pct"].0);
    assert_eq!(
        entries["stats.cor"].0.availability,
        Availability::Recognized
    );
    for (old, new) in [
        ("stats.mean", "stat.mean"),
        ("stats.pct", "stat.percentile"),
        ("stats.sd", "stat.sd"),
        ("stats.cor", "stat.cor"),
        ("arr.diag", "lin.diag"),
    ] {
        assert_ne!(entries[old].0.op, entries[new].0.op, "{old} / {new}");
    }
}

#[test]
fn mathematica_source_footprint() {
    // The canonical lexer counts authored tokens, not virtual layout markers.
    let source = include_str!("../../examples/mathematics/checked-composition.flx");
    let tokens = lexer::lex(source).expect("canonical mathematical example");
    println!("source\tbytes\tlines\tauthored_tokens");
    println!(
        "examples/mathematics/checked-composition.flx\t{}\t{}\t{}",
        source.len(),
        source.lines().count(),
        tokens.len()
    );
}
